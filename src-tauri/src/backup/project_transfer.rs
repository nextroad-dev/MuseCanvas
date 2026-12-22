//! Single-project portable transfer bundle export, inspection, and collision-safe ID-remapped import (F05).
//! Excludes credentials/secrets, verifies SHA-256 checksums for every referenced blob, guarantees zero
//! writes on corrupt/incomplete bundles, preserves full project fidelity (boards, workflows/runs, assets/
//! blobs, source snapshots/provenance/bindings, edit proposals, conversation trash/archive state, version
//! branches/provenance, message blocks/tool calls/usage/errors/sources/instruction metadata, etc.), and
//! remaps all IDs cleanly on collision. Disk materialization and DB commit are two-phase compensated so a
//! failed DB commit never leaves dangling files or committed references to absent blobs.

use crate::backup::archive::{
    extract_zip_archive, validate_archive_rel_path, write_zip_archive_with_overwrite, ArchiveLimits,
    ArchiveSource,
};
use crate::backup::manifest::{sha256_bytes, EXCLUDED_CATEGORIES};
use crate::contract::{AppError, AppResult, ProjectTransferImportResult, ProjectTransferManifest};
use crate::repo;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}
fn default_json_array() -> String {
    "[]".to_owned()
}
fn default_json_object() -> String {
    "{}".to_owned()
}
fn default_system_prompt_mode() -> String {
    "inherit".to_owned()
}
fn default_tool_approval_policy() -> String {
    "ask".to_owned()
}
fn default_running() -> String {
    "running".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectTransferBundle {
    project_id: String,
    name: String,
    description: String,
    icon: String,
    #[serde(default)]
    current_instruction_revision_id: Option<String>,
    #[serde(default)]
    style_override_json: Option<String>,
    conversations: Vec<TransferConversation>,
    messages: Vec<TransferMessage>,
    artifacts: Vec<TransferArtifact>,
    artifact_versions: Vec<TransferArtifactVersion>,
    #[serde(default)]
    board: Option<TransferBoard>,
    #[serde(default)]
    workflows: Vec<TransferWorkflow>,
    #[serde(default)]
    workflow_runs: Vec<TransferWorkflowRun>,
    #[serde(default)]
    assets: Vec<TransferAsset>,
    #[serde(default)]
    project_assets: Vec<TransferProjectAsset>,
    #[serde(default)]
    message_assets: Vec<TransferMessageAsset>,
    #[serde(default)]
    source_snapshots: Vec<TransferSourceSnapshot>,
    #[serde(default)]
    research_runs: Vec<TransferResearchRun>,
    #[serde(default)]
    search_batches: Vec<TransferSearchBatch>,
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
    artifact_edit_proposals: Vec<TransferArtifactEditProposal>,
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
struct TransferArtifactEditProposal {
    id: String,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    target_json: String,
    original_hash: String,
    original_fragment: String,
    proposed_fragment: String,
    #[serde(default)]
    proposed_title: Option<String>,
    #[serde(default)]
    change_summary: String,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    status: String,
    #[serde(default)]
    result_version_id: Option<String>,
    created_at: i64,
    #[serde(default)]
    resolved_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferWorkflowRun {
    run_id: String,
    workflow_id: String,
    #[serde(default = "default_json_array")]
    input_refs_json: String,
    #[serde(default = "default_json_object")]
    param_values_json: String,
    #[serde(default = "default_running")]
    status: String,
    #[serde(default = "default_json_array")]
    completed_step_ids_json: String,
    #[serde(default)]
    checkpoint: Option<String>,
    #[serde(default = "default_json_object")]
    outputs_json: String,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferResearchRun {
    id: String,
    conversation_id: String,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    goal: String,
    #[serde(default = "default_json_array")]
    subquestions_json: String,
    #[serde(default)]
    expected_output: Option<String>,
    mode: String,
    #[serde(default)]
    allowed_provider_id: Option<String>,
    #[serde(default)]
    allowed_provider_name: Option<String>,
    #[serde(default)]
    allowed_provider_kind: Option<String>,
    #[serde(default)]
    allowed_provider_revision: Option<i64>,
    stage: String,
    #[serde(default = "default_budget_limit")]
    budget_limit: i64,
    #[serde(default)]
    budget_used: i64,
    #[serde(default = "default_turn_cap")]
    turn_cap: i64,
    #[serde(default)]
    current_turn: i64,
    #[serde(default)]
    reconfirm_required: bool,
    #[serde(default)]
    error_kind: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
    created_at: i64,
    updated_at: i64,
}
fn default_budget_limit() -> i64 {
    2
}
fn default_turn_cap() -> i64 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferSearchBatch {
    id: String,
    run_id: String,
    seq: i64,
    #[serde(default = "default_turn_index")]
    turn_index: i64,
    #[serde(default)]
    call_id: Option<String>,
    query_hash: String,
    #[serde(default)]
    query_text: String,
    #[serde(default = "default_json_object")]
    filters_json: String,
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    provider_name: Option<String>,
    #[serde(default)]
    provider_kind: Option<String>,
    #[serde(default)]
    provider_revision: Option<i64>,
    status: String,
    #[serde(default)]
    counted_toward_budget: bool,
    #[serde(default)]
    reused_from_batch_id: Option<String>,
    #[serde(default)]
    duration_ms: i64,
    #[serde(default)]
    error_kind: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
    #[serde(default)]
    result_count: i64,
    created_at: i64,
    #[serde(default)]
    completed_at: Option<i64>,
}
fn default_turn_index() -> i64 {
    1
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
    #[serde(default)]
    proposal_id: Option<String>,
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
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    archived_at: Option<i64>,
    #[serde(default)]
    deleted_at: Option<i64>,
    #[serde(default)]
    original_project_id: Option<String>,
    #[serde(default = "default_system_prompt_mode")]
    system_prompt_mode: String,
    #[serde(default)]
    system_prompt_override: Option<String>,
    #[serde(default)]
    context_budget_tokens: Option<i64>,
    #[serde(default)]
    preferred_model_id: Option<String>,
    #[serde(default = "default_tool_approval_policy")]
    tool_approval_policy: String,
    #[serde(default = "default_true")]
    web_search_enabled: bool,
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
    #[serde(default)]
    blocks_json: Option<String>,
    #[serde(default)]
    tool_calls_json: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    usage_json: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    sources_json: Option<String>,
    #[serde(default)]
    project_instruction_revision_id: Option<String>,
    #[serde(default)]
    project_instruction_revision: Option<i64>,
    #[serde(default)]
    edit_target_json: Option<String>,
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
    #[serde(default)]
    message_id: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    call_hash: Option<String>,
    #[serde(default)]
    reverted_from_version_id: Option<String>,
    #[serde(default)]
    copied_from_artifact_id: Option<String>,
    #[serde(default)]
    copied_from_version_id: Option<String>,
    #[serde(default)]
    copied_from_conversation_id: Option<String>,
    #[serde(default)]
    edit_target_json: Option<String>,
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
    #[serde(default)]
    parse_error: Option<String>,
    #[serde(default)]
    meta_json: Option<String>,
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
    #[serde(default)]
    selected_slice_json: Option<String>,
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
    #[serde(default)]
    origin_key: Option<String>,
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
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    provider_display_name: Option<String>,
    #[serde(default)]
    provider_kind: Option<String>,
    #[serde(default)]
    batch_id: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    query_text: Option<String>,
    #[serde(default)]
    asset_id: Option<String>,
    #[serde(default)]
    asset_sha256: Option<String>,
    #[serde(default)]
    asset_name: Option<String>,
    #[serde(default)]
    locator_json: Option<String>,
    #[serde(default = "default_json_array")]
    warnings_json: String,
    #[serde(default)]
    duplicate_of_source_id: Option<String>,
    #[serde(default)]
    republication_of_source_id: Option<String>,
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
    #[serde(default)]
    anchor_json: Option<String>,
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
    #[serde(default)]
    anchor_json: Option<String>,
    verification_status: String,
    created_at: i64,
}

fn remap_id(id: &str, map: &mut BTreeMap<String, String>, collide: bool) -> String {
    if let Some(mapped) = map.get(id) {
        return mapped.clone();
    }
    let next = if collide { repo::new_id() } else { id.to_owned() };
    map.insert(id.to_owned(), next.clone());
    next
}

fn remap_json_value(value: &mut Value, id_map: &BTreeMap<String, String>) -> bool {
    match value {
        Value::String(s) => {
            if let Some(mapped) = id_map.get(s.as_str()) {
                if mapped != s.as_str() {
                    *s = mapped.clone();
                    return true;
                }
            } else if let Some(rest) = s.strip_prefix("conversation:") {
                if let Some(mapped) = id_map.get(rest) {
                    let next = format!("conversation:{mapped}");
                    if next != *s {
                        *s = next;
                        return true;
                    }
                }
            }
            false
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= remap_json_value(item, id_map);
            }
            changed
        }
        Value::Object(obj) => {
            let mut changed = false;
            for v in obj.values_mut() {
                changed |= remap_json_value(v, id_map);
            }
            changed
        }
        _ => false,
    }
}

fn remap_json_text(raw: &str, id_map: &BTreeMap<String, String>) -> String {
    if id_map.is_empty() {
        return raw.to_owned();
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(mut value) => {
            if remap_json_value(&mut value, id_map) {
                serde_json::to_string(&value).unwrap_or_else(|_| raw.to_owned())
            } else {
                raw.to_owned()
            }
        }
        Err(_) => {
            let mut out = raw.to_owned();
            for (old, new) in id_map {
                if old != new {
                    out = out.replace(old, new);
                }
            }
            out
        }
    }
}

fn remap_optional_json_text(
    raw: &Option<String>,
    id_map: &BTreeMap<String, String>,
) -> Option<String> {
    raw.as_deref().map(|text| remap_json_text(text, id_map))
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
    let proj: Option<(String, String, String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT name, description, icon, current_instruction_revision_id, style_override_json
             FROM projects WHERE id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let (name, description, icon, current_instruction_revision_id, style_override_json) =
        proj.ok_or_else(|| AppError::not_found(format!("项目 {project_id} 不存在")))?;

    let mut conv_stmt = conn.prepare(
        "SELECT id, title, created_at, updated_at, COALESCE(archived, 0), archived_at,
                deleted_at, original_project_id, system_prompt_mode, system_prompt_override,
                context_budget_tokens, preferred_model_id, tool_approval_policy,
                COALESCE(web_search_enabled, 1)
         FROM conversations WHERE project_id = ?1 ORDER BY created_at ASC, id ASC",
    )?;
    let conversations: Vec<TransferConversation> = conv_stmt
        .query_map([project_id], |r| {
            Ok(TransferConversation {
                id: r.get(0)?,
                title: r.get(1)?,
                created_at: r.get(2)?,
                updated_at: r.get(3)?,
                archived: r.get::<_, i64>(4)? != 0,
                archived_at: r.get(5)?,
                deleted_at: r.get(6)?,
                original_project_id: r.get(7)?,
                system_prompt_mode: r.get(8)?,
                system_prompt_override: r.get(9)?,
                context_budget_tokens: r.get(10)?,
                preferred_model_id: r.get(11)?,
                tool_approval_policy: r.get(12)?,
                web_search_enabled: r.get::<_, i64>(13)? != 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut messages = Vec::new();
    let mut artifacts = Vec::new();
    let mut artifact_versions = Vec::new();
    let mut message_assets = Vec::new();
    let mut message_sources = Vec::new();
    let mut artifact_version_sources = Vec::new();
    let mut referenced_asset_ids: BTreeSet<String> = BTreeSet::new();
    let mut referenced_source_ids: BTreeSet<String> = BTreeSet::new();
    let mut extra_blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    for c in &conversations {
        let mut m_stmt = conn.prepare(
            "SELECT id, conversation_id, role, content, status, parent_message_id, variant_id,
                    COALESCE(favorite, 0), created_at, blocks, tool_calls, reasoning_content,
                    usage, error, model_id, sources, project_instruction_revision_id,
                    project_instruction_revision, edit_target_json
             FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC",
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
                    blocks_json: r.get(9)?,
                    tool_calls_json: r.get(10)?,
                    reasoning_content: r.get(11)?,
                    usage_json: r.get(12)?,
                    error: r.get(13)?,
                    model_id: r.get(14)?,
                    sources_json: r.get(15)?,
                    project_instruction_revision_id: r.get(16)?,
                    project_instruction_revision: r.get(17)?,
                    edit_target_json: r.get(18)?,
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
                "SELECT id, message_id, source_id, local_label, label_group, position, anchor_json, created_at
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
                        anchor_json: r.get(6)?,
                        created_at: r.get(7)?,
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
             FROM artifacts WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC",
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
                "SELECT id, artifact_id, parent_id, source, message_id, language, content, file_path,
                        sha256, created_at, request_id, tool_call_id, call_hash, title, change_summary,
                        reverted_from_version_id, label, milestone, branch_id, copied_from_artifact_id,
                        copied_from_version_id, copied_from_conversation_id, edit_target_json
                 FROM artifact_versions WHERE artifact_id = ?1 ORDER BY created_at ASC, id ASC",
            )?;
            let raw_versions: Vec<(TransferArtifactVersion, Option<String>)> = v_stmt
                .query_map([&a.id], |r| {
                    let ms_i: i64 = r.get::<_, Option<i64>>(17)?.unwrap_or(0);
                    let file_path: Option<String> = r.get(7)?;
                    Ok((
                        TransferArtifactVersion {
                            id: r.get(0)?,
                            artifact_id: r.get(1)?,
                            parent_id: r.get(2)?,
                            source: r.get(3)?,
                            message_id: r.get(4)?,
                            language: r.get(5)?,
                            content: r.get(6)?,
                            disk_blob_key: None,
                            sha256: r.get(8)?,
                            created_at: r.get(9)?,
                            request_id: r.get(10)?,
                            tool_call_id: r.get(11)?,
                            call_hash: r.get(12)?,
                            title: r.get(13)?,
                            change_summary: r.get(14)?,
                            reverted_from_version_id: r.get(15)?,
                            label: r.get(16)?,
                            milestone: ms_i != 0,
                            branch_id: r.get(18)?,
                            copied_from_artifact_id: r.get(19)?,
                            copied_from_version_id: r.get(20)?,
                            copied_from_conversation_id: r.get(21)?,
                            edit_target_json: r.get(22)?,
                        },
                        file_path,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (mut v, file_path) in raw_versions {
                if v.content.is_none() {
                    if let Some(rel) = file_path.as_deref() {
                        if data_dir.as_os_str().is_empty() {
                            return Err(AppError::internal(format!(
                                "导出失败：作品版本 {} 引用了磁盘文件 {rel}，但未提供数据目录",
                                v.id
                            )));
                        }
                        let abs = data_dir.join(rel);
                        let bytes = std::fs::read(&abs).map_err(|e| {
                            AppError::internal(format!(
                                "导出失败：无法读取作品版本 {} 的磁盘文件 {rel}：{e}",
                                v.id
                            ))
                        })?;
                        let blob_key = format!("blobs/artifact-{}.bin", v.id);
                        extra_blobs.insert(blob_key.clone(), bytes);
                        v.disk_blob_key = Some(blob_key);
                    }
                }
                let mut avs_stmt = conn.prepare(
                    "SELECT id, artifact_id, version_id, source_id, local_label, label_group, position,
                            anchor_json, verification_status, created_at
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
                            anchor_json: r.get(7)?,
                            verification_status: r.get(8)?,
                            created_at: r.get(9)?,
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

    // Project assets (including selected slice state).
    let mut pa_stmt = conn.prepare(
        "SELECT asset_id, display_name, selected_slice_json, selected_for_context, added_at
         FROM project_assets WHERE project_id = ?1 ORDER BY asset_id ASC",
    )?;
    let project_assets: Vec<TransferProjectAsset> = pa_stmt
        .query_map([project_id], |r| {
            let sel: i64 = r.get(3)?;
            Ok(TransferProjectAsset {
                asset_id: r.get(0)?,
                display_name: r.get(1)?,
                selected_slice_json: r.get(2)?,
                selected_for_context: sel != 0,
                added_at: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for pa in &project_assets {
        referenced_asset_ids.insert(pa.asset_id.clone());
    }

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
        for mention in &rows {
            if mention.kind == "file" {
                referenced_asset_ids.insert(mention.target_id.clone());
            } else if mention.kind == "source" {
                referenced_source_ids.insert(mention.target_id.clone());
            }
        }
        message_mentions.extend(rows);
    }

    // Source snapshots with full provenance columns, transitive duplicate/republication references,
    // plus referenced research runs / search batches so every FK-backed provenance column survives.
    let mut source_snapshots: Vec<TransferSourceSnapshot> = Vec::new();
    let mut seen_sources: BTreeSet<String> = BTreeSet::new();
    let mut pending_sources: Vec<String> = referenced_source_ids.iter().cloned().collect();
    let mut referenced_run_ids: BTreeSet<String> = BTreeSet::new();
    let mut referenced_batch_ids: BTreeSet<String> = BTreeSet::new();
    while let Some(sid) = pending_sources.pop() {
        if !seen_sources.insert(sid.clone()) {
            continue;
        }
        if let Some(snap) = conn
            .query_row(
                "SELECT id, kind, origin_key, title, safe_url, canonical_url, domain, retrieved_at,
                        published_at, provider_id, provider_display_name, provider_kind, batch_id,
                        run_id, query_text, snippet, snippet_basis, supports_facts, asset_id,
                        asset_sha256, asset_name, locator_json, warnings_json, duplicate_of_source_id,
                        republication_of_source_id, created_at
                 FROM source_snapshots WHERE id = ?1",
                [&sid],
                |r| {
                    let sf: i64 = r.get(17)?;
                    Ok(TransferSourceSnapshot {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        origin_key: r.get(2)?,
                        title: r.get(3)?,
                        safe_url: r.get(4)?,
                        canonical_url: r.get(5)?,
                        domain: r.get(6)?,
                        retrieved_at: r.get(7)?,
                        published_at: r.get(8)?,
                        provider_id: r.get(9)?,
                        provider_display_name: r.get(10)?,
                        provider_kind: r.get(11)?,
                        batch_id: r.get(12)?,
                        run_id: r.get(13)?,
                        query_text: r.get(14)?,
                        snippet: r.get(15)?,
                        snippet_basis: r.get(16)?,
                        supports_facts: sf != 0,
                        created_at: r.get(25)?,
                        asset_id: r.get(18)?,
                        asset_sha256: r.get(19)?,
                        asset_name: r.get(20)?,
                        locator_json: r.get(21)?,
                        warnings_json: r.get(22)?,
                        duplicate_of_source_id: r.get(23)?,
                        republication_of_source_id: r.get(24)?,
                    })
                },
            )
            .optional()?
        {
            if let Some(aid) = snap.asset_id.as_ref() {
                referenced_asset_ids.insert(aid.clone());
            }
            if let Some(bid) = snap.batch_id.as_ref() {
                referenced_batch_ids.insert(bid.clone());
            }
            if let Some(rid) = snap.run_id.as_ref() {
                referenced_run_ids.insert(rid.clone());
            }
            if let Some(dup) = snap.duplicate_of_source_id.as_ref() {
                if !seen_sources.contains(dup) {
                    pending_sources.push(dup.clone());
                }
            }
            if let Some(rep) = snap.republication_of_source_id.as_ref() {
                if !seen_sources.contains(rep) {
                    pending_sources.push(rep.clone());
                }
            }
            source_snapshots.push(snap);
        }
    }

    // Expand referenced batches/runs transitively (batch.reused_from_batch_id + batch.run_id).
    let mut research_runs: Vec<TransferResearchRun> = Vec::new();
    let mut search_batches: Vec<TransferSearchBatch> = Vec::new();
    let mut seen_runs: BTreeSet<String> = BTreeSet::new();
    let mut seen_batches: BTreeSet<String> = BTreeSet::new();
    loop {
        let next_batch = referenced_batch_ids
            .iter()
            .find(|id| !seen_batches.contains(*id))
            .cloned();
        if let Some(bid) = next_batch {
            seen_batches.insert(bid.clone());
            if let Some(batch) = conn
                .query_row(
                    "SELECT id, run_id, seq, turn_index, call_id, query_hash, query_text, filters_json,
                            provider_id, provider_name, provider_kind, provider_revision, status,
                            counted_toward_budget, reused_from_batch_id, duration_ms, error_kind,
                            error_message, result_count, created_at, completed_at
                     FROM search_batches WHERE id = ?1",
                    [&bid],
                    |r| {
                        Ok(TransferSearchBatch {
                            id: r.get(0)?,
                            run_id: r.get(1)?,
                            seq: r.get(2)?,
                            turn_index: r.get(3)?,
                            call_id: r.get(4)?,
                            query_hash: r.get(5)?,
                            query_text: r.get(6)?,
                            filters_json: r.get(7)?,
                            provider_id: r.get(8)?,
                            provider_name: r.get(9)?,
                            provider_kind: r.get(10)?,
                            provider_revision: r.get(11)?,
                            status: r.get(12)?,
                            counted_toward_budget: r.get::<_, i64>(13)? != 0,
                            reused_from_batch_id: r.get(14)?,
                            duration_ms: r.get(15)?,
                            error_kind: r.get(16)?,
                            error_message: r.get(17)?,
                            result_count: r.get(18)?,
                            created_at: r.get(19)?,
                            completed_at: r.get(20)?,
                        })
                    },
                )
                .optional()?
            {
                referenced_run_ids.insert(batch.run_id.clone());
                if let Some(reused) = batch.reused_from_batch_id.as_ref() {
                    if !seen_batches.contains(reused) {
                        referenced_batch_ids.insert(reused.clone());
                    }
                }
                search_batches.push(batch);
            }
            continue;
        }
        let next_run = referenced_run_ids
            .iter()
            .find(|id| !seen_runs.contains(*id))
            .cloned();
        if let Some(rid) = next_run {
            seen_runs.insert(rid.clone());
            if let Some(run) = conn
                .query_row(
                    "SELECT id, conversation_id, request_id, goal, subquestions_json, expected_output,
                            mode, allowed_provider_id, allowed_provider_name, allowed_provider_kind,
                            allowed_provider_revision, stage, budget_limit, budget_used, turn_cap,
                            current_turn, reconfirm_required, error_kind, error_message, created_at,
                            updated_at
                     FROM research_runs WHERE id = ?1",
                    [&rid],
                    |r| {
                        Ok(TransferResearchRun {
                            id: r.get(0)?,
                            conversation_id: r.get(1)?,
                            request_id: r.get(2)?,
                            goal: r.get(3)?,
                            subquestions_json: r.get(4)?,
                            expected_output: r.get(5)?,
                            mode: r.get(6)?,
                            allowed_provider_id: r.get(7)?,
                            allowed_provider_name: r.get(8)?,
                            allowed_provider_kind: r.get(9)?,
                            allowed_provider_revision: r.get(10)?,
                            stage: r.get(11)?,
                            budget_limit: r.get(12)?,
                            budget_used: r.get(13)?,
                            turn_cap: r.get(14)?,
                            current_turn: r.get(15)?,
                            reconfirm_required: r.get::<_, i64>(16)? != 0,
                            error_kind: r.get(17)?,
                            error_message: r.get(18)?,
                            created_at: r.get(19)?,
                            updated_at: r.get(20)?,
                        })
                    },
                )
                .optional()?
            {
                research_runs.push(run);
            }
            continue;
        }
        break;
    }

    // Project brand must be read before asset export so assets referenced only by
    // `project_brands.asset_ids_json` are packaged together with their blobs.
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
    if let Some(ref brand) = project_brand {
        let brand_asset_ids: Vec<String> =
            serde_json::from_str(&brand.asset_ids_json).unwrap_or_default();
        for aid in brand_asset_ids {
            referenced_asset_ids.insert(aid);
        }
    }

    // Assets (including those referenced only by project brands, source snapshots, or mentions)
    // and their binary blobs.
    let mut assets = Vec::new();
    for aid in &referenced_asset_ids {
        if let Some(mut a) = conn
            .query_row(
                "SELECT id, sha256, original_name, kind, mime, size_bytes, relative_path,
                        parse_status, parse_error, meta_json, confirmed, created_at, updated_at
                 FROM assets WHERE id = ?1",
                [aid],
                |r| {
                    let conf: i64 = r.get(10)?;
                    Ok(TransferAsset {
                        id: r.get(0)?,
                        sha256: r.get(1)?,
                        original_name: r.get(2)?,
                        kind: r.get(3)?,
                        mime: r.get(4)?,
                        size_bytes: r.get(5)?,
                        relative_path: r.get(6)?,
                        parse_status: r.get(7)?,
                        parse_error: r.get(8)?,
                        meta_json: r.get(9)?,
                        confirmed: conf != 0,
                        blob_key: None,
                        created_at: r.get(11)?,
                        updated_at: r.get(12)?,
                    })
                },
            )
            .optional()?
        {
            if data_dir.as_os_str().is_empty() {
                return Err(AppError::internal(format!(
                    "导出失败：资产 {} 需要数据目录以打包二进制文件",
                    a.id
                )));
            }
            let bytes =
                crate::attachments::store::read_object_bytes(data_dir, &a.relative_path, &a.sha256)
                    .map_err(|e| {
                        AppError::internal(format!(
                            "导出失败：无法读取资产 {} 的二进制文件 {}：{}",
                            a.id, a.relative_path, e.message
                        ))
                    })?;
            let key = format!("blobs/asset-{}.bin", a.sha256);
            extra_blobs.insert(key.clone(), bytes);
            a.blob_key = Some(key);
            assets.push(a);
        }
    }

    let exported_artifact_ids: BTreeSet<String> = artifacts.iter().map(|a| a.id.clone()).collect();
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
    let mut artifact_edit_proposals = Vec::new();
    for c in &conversations {
        let mut stmt = conn.prepare(
            "SELECT id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
                    original_fragment, proposed_fragment, proposed_title, change_summary,
                    request_id, call_id, status, result_version_id, created_at, resolved_at
             FROM artifact_edit_proposals WHERE conversation_id = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows: Vec<TransferArtifactEditProposal> = stmt
            .query_map([&c.id], |r| {
                Ok(TransferArtifactEditProposal {
                    id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    artifact_id: r.get(2)?,
                    base_version_id: r.get(3)?,
                    target_json: r.get(4)?,
                    original_hash: r.get(5)?,
                    original_fragment: r.get(6)?,
                    proposed_fragment: r.get(7)?,
                    proposed_title: r.get(8)?,
                    change_summary: r.get(9)?,
                    request_id: r.get(10)?,
                    call_id: r.get(11)?,
                    status: r.get(12)?,
                    result_version_id: r.get(13)?,
                    created_at: r.get(14)?,
                    resolved_at: r.get(15)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        artifact_edit_proposals.extend(rows);
    }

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
            "SELECT id, conversation_id, artifact_id, base_version_id, region_json, note, proposal_id, status, created_at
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
                    proposal_id: r.get(6)?,
                    status: r.get(7)?,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        region_annotations.extend(rows);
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
         FROM project_workflows WHERE project_id = ?1 ORDER BY created_at ASC, id ASC",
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

    let mut workflow_runs = Vec::new();
    for wf in &workflows {
        let mut stmt = conn.prepare(
            "SELECT run_id, workflow_id, input_refs_json, param_values_json, status,
                    completed_step_ids_json, checkpoint, outputs_json, created_at, updated_at
             FROM workflow_runs WHERE workflow_id = ?1 ORDER BY created_at ASC, run_id ASC",
        )?;
        let rows: Vec<TransferWorkflowRun> = stmt
            .query_map([&wf.id], |r| {
                Ok(TransferWorkflowRun {
                    run_id: r.get(0)?,
                    workflow_id: r.get(1)?,
                    input_refs_json: r.get(2)?,
                    param_values_json: r.get(3)?,
                    status: r.get(4)?,
                    completed_step_ids_json: r.get(5)?,
                    checkpoint: r.get(6)?,
                    outputs_json: r.get(7)?,
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        workflow_runs.extend(rows);
    }

    let bundle = ProjectTransferBundle {
        project_id: project_id.to_owned(),
        name: name.clone(),
        description,
        icon,
        current_instruction_revision_id,
        style_override_json,
        conversations,
        messages,
        artifacts,
        artifact_versions,
        board,
        workflows,
        workflow_runs,
        assets,
        project_assets,
        message_assets,
        source_snapshots,
        research_runs,
        search_batches,
        message_sources,
        artifact_version_sources,
        message_mentions,
        project_brand,
        artifact_dependencies,
        instruction_revisions,
        artifact_edit_proposals,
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
    counts.insert("workflowRuns".into(), bundle.workflow_runs.len() as u64);
    counts.insert("assets".into(), bundle.assets.len() as u64);
    counts.insert("sources".into(), bundle.source_snapshots.len() as u64);
    counts.insert("boards".into(), if bundle.board.is_some() { 1 } else { 0 });
    counts.insert("proposals".into(), bundle.artifact_edit_proposals.len() as u64);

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

fn validate_bundle_blobs(
    bundle: &ProjectTransferBundle,
    blobs: &BTreeMap<String, Vec<u8>>,
) -> AppResult<()> {
    for v in &bundle.artifact_versions {
        if v.content.is_none() && v.disk_blob_key.is_none() {
            return Err(AppError::invalid(format!(
                "迁移包损坏：作品版本 {} 既无文本内容也无二进制数据，已拒绝导入（零写入）",
                v.id
            )));
        }
        if let Some(key) = v.disk_blob_key.as_deref() {
            let bytes = blobs.get(key).ok_or_else(|| {
                AppError::invalid(format!(
                    "迁移包损坏：缺少作品版本 {} 的二进制数据 {key}，已拒绝导入（零写入）",
                    v.id
                ))
            })?;
            if let Some(expected) = v
                .sha256
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let actual = sha256_bytes(bytes);
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(AppError::invalid(format!(
                        "迁移包作品版本 {} 的二进制校验和不匹配，已拒绝导入（零写入）",
                        v.id
                    )));
                }
            }
        }
    }

    let mut assets_by_id: BTreeMap<&str, &TransferAsset> = BTreeMap::new();
    for asset in &bundle.assets {
        assets_by_id.insert(asset.id.as_str(), asset);
    }
    for asset in &bundle.assets {
        let key = asset.blob_key.as_deref().ok_or_else(|| {
            AppError::invalid(format!(
                "迁移包损坏：资产 {} 缺少二进制数据引用，已拒绝导入（零写入）",
                asset.id
            ))
        })?;
        let bytes = blobs.get(key).ok_or_else(|| {
            AppError::invalid(format!(
                "迁移包损坏：缺少资产 {} 的二进制数据 {key}，已拒绝导入（零写入）",
                asset.id
            ))
        })?;
        let actual = sha256_bytes(bytes);
        if !actual.eq_ignore_ascii_case(asset.sha256.trim()) {
            return Err(AppError::invalid(format!(
                "迁移包资产 {} 的二进制校验和不匹配，已拒绝导入（零写入）",
                asset.id
            )));
        }
    }

    let require_referenced_asset = |context: &str, aid: &str| -> AppResult<()> {
        let asset = assets_by_id.get(aid).ok_or_else(|| {
            AppError::invalid(format!(
                "迁移包损坏：{context} 引用的资产 {aid} 缺失，已拒绝导入（零写入）"
            ))
        })?;
        let key = asset.blob_key.as_deref().ok_or_else(|| {
            AppError::invalid(format!(
                "迁移包损坏：{context} 引用的资产 {aid} 缺少二进制数据，已拒绝导入（零写入）"
            ))
        })?;
        if !blobs.contains_key(key) {
            return Err(AppError::invalid(format!(
                "迁移包损坏：{context} 引用的资产 {aid} 二进制数据缺失，已拒绝导入（零写入）"
            )));
        }
        Ok(())
    };

    if let Some(ref brand) = bundle.project_brand {
        let brand_asset_ids: Vec<String> = serde_json::from_str(&brand.asset_ids_json).map_err(|_| {
            AppError::invalid("迁移包损坏：项目品牌资产列表无法解析，已拒绝导入（零写入）")
        })?;
        for aid in brand_asset_ids {
            require_referenced_asset("项目品牌", &aid)?;
        }
    }
    for pa in &bundle.project_assets {
        require_referenced_asset("项目资产", &pa.asset_id)?;
    }
    for ma in &bundle.message_assets {
        require_referenced_asset("消息附件", &ma.asset_id)?;
    }
    for mention in &bundle.message_mentions {
        if mention.kind == "file" {
            require_referenced_asset("消息提及", &mention.target_id)?;
        }
    }

    let snapshot_ids: BTreeSet<&str> = bundle
        .source_snapshots
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    let batch_ids: BTreeSet<&str> = bundle.search_batches.iter().map(|b| b.id.as_str()).collect();
    let run_ids: BTreeSet<&str> = bundle.research_runs.iter().map(|r| r.id.as_str()).collect();
    for snap in &bundle.source_snapshots {
        if let Some(aid) = snap.asset_id.as_deref() {
            require_referenced_asset(&format!("来源快照 {}", snap.id), aid)?;
        }
        if let Some(dup) = snap.duplicate_of_source_id.as_deref() {
            if !snapshot_ids.contains(dup) {
                return Err(AppError::invalid(format!(
                    "迁移包损坏：来源快照 {} 引用的重复来源 {dup} 缺失，已拒绝导入（零写入）",
                    snap.id
                )));
            }
        }
        if let Some(rep) = snap.republication_of_source_id.as_deref() {
            if !snapshot_ids.contains(rep) {
                return Err(AppError::invalid(format!(
                    "迁移包损坏：来源快照 {} 引用的转载来源 {rep} 缺失，已拒绝导入（零写入）",
                    snap.id
                )));
            }
        }
        if let Some(bid) = snap.batch_id.as_deref() {
            if !batch_ids.contains(bid) {
                return Err(AppError::invalid(format!(
                    "迁移包损坏：来源快照 {} 引用的检索批次 {bid} 缺失，已拒绝导入（零写入）",
                    snap.id
                )));
            }
        }
        if let Some(rid) = snap.run_id.as_deref() {
            if !run_ids.contains(rid) {
                return Err(AppError::invalid(format!(
                    "迁移包损坏：来源快照 {} 引用的研究运行 {rid} 缺失，已拒绝导入（零写入）",
                    snap.id
                )));
            }
        }
    }
    Ok(())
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
            validate_archive_rel_path(rel)?;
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
        validate_bundle_blobs(&bundle, &blobs)?;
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
    tmp: PathBuf,
    final_path: PathBuf,
    backup: Option<PathBuf>,
    materialized: bool,
}

/// Two-phase staged file materialization:
/// 1. Stage all blobs as temp files (tracking any directories created).
/// 2. Materialize every temp file to its final path before DB commit, keeping backups of overwritten files.
/// 3. Commit DB only after all renames succeed; if any rename or DB commit fails, restore backups and remove
///    all newly materialized files/temp files/created directories.
struct PendingTransferFiles {
    files: Vec<PendingTransferFile>,
    created_dirs: Vec<PathBuf>,
    finished: bool,
}

impl PendingTransferFiles {
    fn new() -> Self {
        Self {
            files: Vec::new(),
            created_dirs: Vec::new(),
            finished: false,
        }
    }

    fn ensure_parent_dirs(&mut self, final_path: &Path) -> AppResult<()> {
        let Some(parent) = final_path.parent() else {
            return Ok(());
        };
        if parent.as_os_str().is_empty() || parent.exists() {
            return Ok(());
        }
        let mut missing: Vec<PathBuf> = Vec::new();
        let mut cur = parent.to_path_buf();
        while !cur.as_os_str().is_empty() && !cur.exists() {
            missing.push(cur.clone());
            match cur.parent() {
                Some(p) if !p.as_os_str().is_empty() => cur = p.to_path_buf(),
                _ => break,
            }
        }
        std::fs::create_dir_all(parent)
            .map_err(|e| AppError::internal(format!("创建迁移目标目录失败：{e}")))?;
        missing.reverse();
        self.created_dirs.extend(missing);
        Ok(())
    }

    fn stage(&mut self, final_path: PathBuf, bytes: &[u8]) -> AppResult<()> {
        self.ensure_parent_dirs(&final_path)?;
        let tmp = final_path.with_file_name(format!(".xfer-{}.tmp", repo::new_id()));
        if let Err(e) = std::fs::write(&tmp, bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(AppError::internal(format!("写入迁移暂存文件失败：{e}")));
        }
        self.files.push(PendingTransferFile {
            tmp,
            final_path,
            backup: None,
            materialized: false,
        });
        Ok(())
    }

    fn materialize(&mut self) -> AppResult<()> {
        for i in 0..self.files.len() {
            if self.files[i].final_path.exists() {
                let backup = self.files[i]
                    .final_path
                    .with_file_name(format!(".xfer-{}.bak", repo::new_id()));
                if let Err(e) = std::fs::rename(&self.files[i].final_path, &backup) {
                    self.rollback();
                    return Err(AppError::internal(format!(
                        "提交迁移落盘文件前备份旧文件失败：{e}"
                    )));
                }
                self.files[i].backup = Some(backup);
            }
            match std::fs::rename(&self.files[i].tmp, &self.files[i].final_path) {
                Ok(()) => {
                    self.files[i].materialized = true;
                }
                Err(e) => {
                    self.rollback();
                    return Err(AppError::internal(format!("提交迁移落盘文件失败：{e}")));
                }
            }
        }
        Ok(())
    }

    fn rollback(&mut self) {
        for file in self.files.iter_mut().rev() {
            if file.materialized {
                let _ = std::fs::remove_file(&file.final_path);
                file.materialized = false;
            }
            if let Some(backup) = file.backup.take() {
                if backup.exists() {
                    let _ = std::fs::rename(&backup, &file.final_path);
                }
            }
            let _ = std::fs::remove_file(&file.tmp);
        }
        for dir in self.created_dirs.iter().rev() {
            let _ = std::fs::remove_dir(dir);
        }
        self.created_dirs.clear();
        self.finished = true;
    }

    fn finalize(mut self) {
        for file in &mut self.files {
            if let Some(backup) = file.backup.take() {
                let _ = std::fs::remove_file(backup);
            }
        }
        self.finished = true;
    }
}

impl Drop for PendingTransferFiles {
    fn drop(&mut self) {
        if !self.finished {
            self.rollback();
        }
    }
}

pub fn import_project_transfer_with_data_dir(
    conn: &Connection,
    data_dir: &Path,
    archive_path: &Path,
) -> AppResult<ProjectTransferImportResult> {
    let (manifest, bundle, blobs) = read_and_verify_bundle(archive_path)?;
    // Defensive second validation before any DB transaction or disk staging.
    validate_bundle_blobs(&bundle, &blobs)?;

    let mut pending_files = PendingTransferFiles::new();
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [&bundle.project_id],
        |r| r.get(0),
    )?;

    let now = repo::now_ms();
    let mut id_map: BTreeMap<String, String> = BTreeMap::new();
    let new_project_id = remap_id(&bundle.project_id, &mut id_map, exists);

    // Pre-register all entity IDs so forward references, parent chains, branch groupings, proposals
    // and workflow-run JSON references resolve consistently before rows are inserted.
    for c in &bundle.conversations {
        remap_id(&c.id, &mut id_map, exists);
    }
    for m in &bundle.messages {
        remap_id(&m.id, &mut id_map, exists);
    }
    for a in &bundle.artifacts {
        remap_id(&a.id, &mut id_map, exists);
    }
    for v in &bundle.artifact_versions {
        remap_id(&v.id, &mut id_map, exists);
        if let Some(branch) = v.branch_id.as_deref() {
            remap_id(branch, &mut id_map, exists);
        }
    }
    for asset in &bundle.assets {
        // Assets are deduplicated by sha256 on import; resolve that mapping up front so JSON
        // columns inserted earlier (e.g. message tool calls) reference the same final asset row.
        if let Some(existing_id) = conn
            .query_row(
                "SELECT id FROM assets WHERE sha256 = ?1",
                [&asset.sha256],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            id_map.insert(asset.id.clone(), existing_id);
        } else {
            remap_id(&asset.id, &mut id_map, exists);
        }
    }
    for snap in &bundle.source_snapshots {
        remap_id(&snap.id, &mut id_map, exists);
    }
    for rev in &bundle.instruction_revisions {
        remap_id(&rev.id, &mut id_map, exists);
    }
    for wf in &bundle.workflows {
        remap_id(&wf.id, &mut id_map, exists);
    }
    for run in &bundle.workflow_runs {
        remap_id(&run.run_id, &mut id_map, exists);
    }
    for proposal in &bundle.artifact_edit_proposals {
        remap_id(&proposal.id, &mut id_map, exists);
    }
    for rr in &bundle.research_runs {
        remap_id(&rr.id, &mut id_map, exists);
    }
    for batch in &bundle.search_batches {
        remap_id(&batch.id, &mut id_map, exists);
    }

    let tx = conn.unchecked_transaction()?;

    let import_name = if exists {
        format!("{} (导入副本)", bundle.name)
    } else {
        bundle.name.clone()
    };
    tx.execute(
        "INSERT INTO projects
         (id, name, description, icon, archived, current_instruction_revision_id, style_override_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, NULL, ?5, ?6, ?6)",
        params![
            new_project_id,
            import_name,
            bundle.description,
            bundle.icon,
            bundle.style_override_json,
            now
        ],
    )?;

    for c in &bundle.conversations {
        let new_cid = remap_id(&c.id, &mut id_map, exists);
        let original_project_id = match c.original_project_id.as_deref() {
            Some(orig) => {
                if orig == bundle.project_id {
                    Some(new_project_id.clone())
                } else {
                    Some(id_map.get(orig).cloned().unwrap_or_else(|| orig.to_owned()))
                }
            }
            None => None,
        };
        tx.execute(
            "INSERT INTO conversations
             (id, title, project_id, created_at, updated_at, system_prompt_mode,
              system_prompt_override, context_budget_tokens, preferred_model_id,
              tool_approval_policy, web_search_enabled, archived, archived_at, deleted_at,
              original_project_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                new_cid,
                c.title,
                new_project_id,
                c.created_at,
                c.updated_at,
                c.system_prompt_mode,
                c.system_prompt_override,
                c.context_budget_tokens,
                c.preferred_model_id,
                c.tool_approval_policy,
                if c.web_search_enabled { 1i64 } else { 0i64 },
                if c.archived { 1i64 } else { 0i64 },
                c.archived_at,
                c.deleted_at,
                original_project_id,
            ],
        )?;
    }

    // Research runs & batches must be present before source snapshots (FK provenance).
    for rr in &bundle.research_runs {
        let new_rrid = remap_id(&rr.id, &mut id_map, exists);
        let new_cid = id_map
            .get(&rr.conversation_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：研究运行引用的会话 {} 缺失", rr.conversation_id)))?;
        tx.execute(
            "INSERT INTO research_runs
             (id, conversation_id, request_id, goal, subquestions_json, expected_output, mode,
              allowed_provider_id, allowed_provider_name, allowed_provider_kind,
              allowed_provider_revision, stage, budget_limit, budget_used, turn_cap,
              current_turn, reconfirm_required, error_kind, error_message, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            params![
                new_rrid,
                new_cid,
                rr.request_id,
                rr.goal,
                rr.subquestions_json,
                rr.expected_output,
                rr.mode,
                rr.allowed_provider_id,
                rr.allowed_provider_name,
                rr.allowed_provider_kind,
                rr.allowed_provider_revision,
                rr.stage,
                rr.budget_limit,
                rr.budget_used,
                rr.turn_cap,
                rr.current_turn,
                if rr.reconfirm_required { 1i64 } else { 0i64 },
                rr.error_kind,
                rr.error_message,
                rr.created_at,
                rr.updated_at,
            ],
        )?;
    }
    for batch in &bundle.search_batches {
        let new_bid = remap_id(&batch.id, &mut id_map, exists);
        let new_run = id_map
            .get(&batch.run_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：检索批次引用的研究运行 {} 缺失", batch.run_id)))?;
        tx.execute(
            "INSERT INTO search_batches
             (id, run_id, seq, turn_index, call_id, query_hash, query_text, filters_json,
              provider_id, provider_name, provider_kind, provider_revision, status,
              counted_toward_budget, reused_from_batch_id, duration_ms, error_kind, error_message,
              result_count, created_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                new_bid,
                new_run,
                batch.seq,
                batch.turn_index,
                batch.call_id,
                batch.query_hash,
                batch.query_text,
                batch.filters_json,
                batch.provider_id,
                batch.provider_name,
                batch.provider_kind,
                batch.provider_revision,
                batch.status,
                if batch.counted_toward_budget { 1i64 } else { 0i64 },
                batch.duration_ms,
                batch.error_kind,
                batch.error_message,
                batch.result_count,
                batch.created_at,
                batch.completed_at,
            ],
        )?;
    }
    for batch in &bundle.search_batches {
        if let Some(reused) = batch.reused_from_batch_id.as_deref() {
            if let (Some(new_bid), Some(new_reused)) = (
                id_map.get(&batch.id).cloned(),
                id_map.get(reused).cloned(),
            ) {
                tx.execute(
                    "UPDATE search_batches SET reused_from_batch_id = ?1 WHERE id = ?2",
                    params![new_reused, new_bid],
                )?;
            }
        }
    }

    for rev in &bundle.instruction_revisions {
        let new_rev_id = remap_id(&rev.id, &mut id_map, exists);
        tx.execute(
            "INSERT OR REPLACE INTO project_instruction_revisions (id, project_id, revision, content, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![new_rev_id, new_project_id, rev.revision, rev.content, rev.created_at],
        )?;
    }
    if let Some(cur) = bundle.current_instruction_revision_id.as_deref() {
        if let Some(new_rev_id) = id_map.get(cur).cloned() {
            tx.execute(
                "UPDATE projects SET current_instruction_revision_id = ?1 WHERE id = ?2",
                params![new_rev_id, new_project_id],
            )?;
        }
    }

    for m in &bundle.messages {
        let new_mid = remap_id(&m.id, &mut id_map, exists);
        let new_cid = id_map
            .get(&m.conversation_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：消息引用的会话 {} 缺失", m.conversation_id)))?;
        let new_parent = m
            .parent_message_id
            .as_deref()
            .and_then(|p| id_map.get(p).cloned());
        let new_instr_rev = m
            .project_instruction_revision_id
            .as_deref()
            .and_then(|rid| id_map.get(rid).cloned());
        let tool_calls_json = remap_optional_json_text(&m.tool_calls_json, &id_map);
        let sources_json = remap_optional_json_text(&m.sources_json, &id_map);
        let edit_target_json = remap_optional_json_text(&m.edit_target_json, &id_map);
        tx.execute(
            "INSERT INTO messages
             (id, conversation_id, role, content, status, parent_message_id, variant_id, favorite,
              created_at, blocks, tool_calls, reasoning_content, usage, error, model_id, sources,
              project_instruction_revision_id, project_instruction_revision, edit_target_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                new_mid,
                new_cid,
                m.role,
                m.content,
                m.status,
                new_parent,
                m.variant_id,
                if m.favorite { 1i64 } else { 0i64 },
                m.created_at,
                m.blocks_json,
                tool_calls_json,
                m.reasoning_content,
                m.usage_json,
                m.error,
                m.model_id,
                sources_json,
                new_instr_rev,
                m.project_instruction_revision,
                edit_target_json,
            ],
        )?;
    }

    for a in &bundle.artifacts {
        let new_aid = remap_id(&a.id, &mut id_map, exists);
        let new_cid = id_map
            .get(&a.conversation_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：作品引用的会话 {} 缺失", a.conversation_id)))?;
        tx.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6)",
            params![new_aid, new_cid, a.r#type, a.title, a.created_at, a.updated_at],
        )?;
    }

    for v in &bundle.artifact_versions {
        let new_vid = remap_id(&v.id, &mut id_map, exists);
        let new_aid = id_map
            .get(&v.artifact_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：作品版本引用的作品 {} 缺失", v.artifact_id)))?;
        let new_msg = v
            .message_id
            .as_deref()
            .and_then(|mid| id_map.get(mid).cloned());
        let new_branch = v
            .branch_id
            .as_deref()
            .map(|branch| remap_id(branch, &mut id_map, exists));
        let map_or_keep = |id: &Option<String>| -> Option<String> {
            id.as_deref()
                .map(|raw| id_map.get(raw).cloned().unwrap_or_else(|| raw.to_owned()))
        };
        let new_copied_artifact = map_or_keep(&v.copied_from_artifact_id);
        let new_copied_version = map_or_keep(&v.copied_from_version_id);
        let new_copied_conv = map_or_keep(&v.copied_from_conversation_id);
        let (restored_content, restored_file_path) = if let Some(ref c) = v.content {
            (Some(c.clone()), None)
        } else if let Some(ref key) = v.disk_blob_key {
            let bytes = blobs.get(key).ok_or_else(|| {
                AppError::invalid(format!(
                    "迁移包损坏：缺少作品版本 {} 的二进制数据 {key}",
                    v.id
                ))
            })?;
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
        };
        let (request_id, tool_call_id) = match (v.request_id.as_deref(), v.tool_call_id.as_deref()) {
            (Some(req), Some(tool)) => {
                let taken: i64 = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE request_id = ?1 AND tool_call_id = ?2)",
                    params![req, tool],
                    |r| r.get(0),
                )?;
                if taken != 0 {
                    (None, None)
                } else {
                    (Some(req.to_owned()), Some(tool.to_owned()))
                }
            }
            _ => (v.request_id.clone(), v.tool_call_id.clone()),
        };
        let edit_target_json = remap_optional_json_text(&v.edit_target_json, &id_map);
        tx.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256,
              created_at, request_id, tool_call_id, call_hash, title, change_summary,
              reverted_from_version_id, label, milestone, branch_id, copied_from_artifact_id,
              copied_from_version_id, copied_from_conversation_id, edit_target_json)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            params![
                new_vid,
                new_aid,
                v.source,
                new_msg,
                v.language,
                restored_content,
                restored_file_path,
                v.sha256,
                v.created_at,
                request_id,
                tool_call_id,
                v.call_hash,
                v.title,
                v.change_summary,
                v.label,
                if v.milestone { 1i64 } else { 0i64 },
                new_branch,
                new_copied_artifact,
                new_copied_version,
                new_copied_conv,
                edit_target_json,
            ],
        )?;
    }
    for v in &bundle.artifact_versions {
        let new_vid = remap_id(&v.id, &mut id_map, exists);
        if let Some(parent) = v.parent_id.as_deref() {
            let new_parent = id_map
                .get(parent)
                .cloned()
                .ok_or_else(|| AppError::invalid(format!("迁移包损坏：作品版本父版本 {parent} 缺失")))?;
            tx.execute(
                "UPDATE artifact_versions SET parent_id = ?1 WHERE id = ?2",
                params![new_parent, new_vid],
            )?;
        }
        if let Some(reverted) = v.reverted_from_version_id.as_deref() {
            let new_reverted = id_map
                .get(reverted)
                .cloned()
                .ok_or_else(|| AppError::invalid(format!("迁移包损坏：回退目标版本 {reverted} 缺失")))?;
            tx.execute(
                "UPDATE artifact_versions SET reverted_from_version_id = ?1 WHERE id = ?2",
                params![new_reverted, new_vid],
            )?;
        }
    }

    for a in &bundle.artifacts {
        if let Some(ref cur) = a.current_version_id {
            let new_aid = remap_id(&a.id, &mut id_map, exists);
            let Some(new_vid) = id_map.get(cur).cloned() else {
                return Err(AppError::invalid(format!(
                    "迁移包损坏：作品 {} 的当前版本 {cur} 缺失",
                    a.id
                )));
            };
            tx.execute(
                "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
                params![new_vid, new_aid],
            )?;
        }
    }

    // Restore deduplicated assets and their binary blobs.
    for asset in &bundle.assets {
        let existing_asset: Option<(String, String)> = tx
            .query_row(
                "SELECT id, relative_path FROM assets WHERE sha256 = ?1",
                [&asset.sha256],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((eid, existing_rel_path)) = existing_asset {
            // Reuse the existing DB row, but still materialize the blob if the target data
            // directory does not yet contain it (e.g. same DB imported with a fresh data dir).
            if let Some(ref key) = asset.blob_key {
                let bytes = blobs.get(key).ok_or_else(|| {
                    AppError::invalid(format!(
                        "迁移包损坏：缺少资产 {} 的二进制数据 {key}",
                        asset.id
                    ))
                })?;
                if !data_dir.as_os_str().is_empty()
                    && !data_dir.join(&existing_rel_path).exists()
                {
                    validate_archive_rel_path(&existing_rel_path)?;
                    pending_files.stage(data_dir.join(&existing_rel_path), bytes)?;
                }
            }
            id_map.insert(asset.id.clone(), eid);
            continue;
        }
        let new_aid = remap_id(&asset.id, &mut id_map, exists);
        let rel_path = asset.relative_path.clone();
        if let Some(ref key) = asset.blob_key {
            let bytes = blobs.get(key).ok_or_else(|| {
                AppError::invalid(format!(
                    "迁移包损坏：缺少资产 {} 的二进制数据 {key}",
                    asset.id
                ))
            })?;
            if !data_dir.as_os_str().is_empty() {
                validate_archive_rel_path(&rel_path)?;
                let abs = data_dir.join(&rel_path);
                pending_files.stage(abs, bytes)?;
            }
        }
        tx.execute(
            "INSERT INTO assets
             (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status,
              parse_error, meta_json, ref_count, confirmed, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12, ?13)",
            params![
                new_aid,
                asset.sha256,
                asset.original_name,
                asset.kind,
                asset.mime,
                asset.size_bytes,
                rel_path,
                asset.parse_status,
                asset.parse_error,
                asset.meta_json,
                if asset.confirmed { 1i64 } else { 0i64 },
                asset.created_at,
                asset.updated_at,
            ],
        )?;
    }

    for pa in &bundle.project_assets {
        let target_asset_id = id_map
            .get(&pa.asset_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：项目资产 {} 缺失", pa.asset_id)))?;
        tx.execute(
            "INSERT OR IGNORE INTO project_assets
             (project_id, asset_id, display_name, selected_slice_json, selected_for_context, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                new_project_id,
                target_asset_id,
                pa.display_name,
                pa.selected_slice_json,
                if pa.selected_for_context { 1i64 } else { 0i64 },
                pa.added_at,
            ],
        )?;
        tx.execute(
            "UPDATE assets SET ref_count = ref_count + 1 WHERE id = ?1",
            [&target_asset_id],
        )?;
    }

    for ma in &bundle.message_assets {
        let new_id = remap_id(&ma.id, &mut id_map, exists);
        let new_mid = id_map
            .get(&ma.message_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：消息附件引用的消息 {} 缺失", ma.message_id)))?;
        let target_asset_id = id_map
            .get(&ma.asset_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：消息附件引用的资产 {} 缺失", ma.asset_id)))?;
        tx.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                new_id,
                new_mid,
                target_asset_id,
                ma.local_label,
                ma.slice_json,
                if ma.selected_for_send { 1i64 } else { 0i64 },
                ma.created_at,
            ],
        )?;
        tx.execute(
            "UPDATE assets SET ref_count = ref_count + 1 WHERE id = ?1",
            [&target_asset_id],
        )?;
    }

    for snap in &bundle.source_snapshots {
        let new_sid = remap_id(&snap.id, &mut id_map, exists);
        let new_batch = snap
            .batch_id
            .as_deref()
            .and_then(|bid| id_map.get(bid).cloned());
        let new_run = snap
            .run_id
            .as_deref()
            .and_then(|rid| id_map.get(rid).cloned());
        let new_asset = snap
            .asset_id
            .as_deref()
            .and_then(|aid| id_map.get(aid).cloned());
        let new_dup = snap
            .duplicate_of_source_id
            .as_deref()
            .and_then(|sid| id_map.get(sid).cloned());
        let new_rep = snap
            .republication_of_source_id
            .as_deref()
            .and_then(|sid| id_map.get(sid).cloned());
        tx.execute(
            "INSERT INTO source_snapshots
             (id, kind, origin_key, title, safe_url, canonical_url, domain, retrieved_at,
              published_at, provider_id, provider_display_name, provider_kind, batch_id, run_id,
              query_text, snippet, snippet_basis, supports_facts, asset_id, asset_sha256,
              asset_name, locator_json, warnings_json, duplicate_of_source_id,
              republication_of_source_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
            params![
                new_sid,
                snap.kind,
                snap.origin_key,
                snap.title,
                snap.safe_url,
                snap.canonical_url,
                snap.domain,
                snap.retrieved_at,
                snap.published_at,
                snap.provider_id,
                snap.provider_display_name,
                snap.provider_kind,
                new_batch,
                new_run,
                snap.query_text,
                snap.snippet,
                snap.snippet_basis,
                if snap.supports_facts { 1i64 } else { 0i64 },
                new_asset,
                snap.asset_sha256,
                snap.asset_name,
                snap.locator_json,
                snap.warnings_json,
                new_dup,
                new_rep,
                snap.created_at,
            ],
        )?;
    }

    for ms in &bundle.message_sources {
        let new_id = remap_id(&ms.id, &mut id_map, exists);
        let new_mid = id_map
            .get(&ms.message_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：来源绑定引用的消息 {} 缺失", ms.message_id)))?;
        let new_sid = id_map
            .get(&ms.source_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：来源绑定引用的来源快照 {} 缺失", ms.source_id)))?;
        tx.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, anchor_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                new_id,
                new_mid,
                new_sid,
                ms.local_label,
                ms.label_group,
                ms.position,
                ms.anchor_json,
                ms.created_at,
            ],
        )?;
    }

    for avs in &bundle.artifact_version_sources {
        let new_id = remap_id(&avs.id, &mut id_map, exists);
        let new_aid = id_map
            .get(&avs.artifact_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：版本来源绑定引用的作品 {} 缺失", avs.artifact_id)))?;
        let new_vid = id_map
            .get(&avs.version_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：版本来源绑定引用的版本 {} 缺失", avs.version_id)))?;
        let new_sid = id_map
            .get(&avs.source_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：版本来源绑定引用的来源快照 {} 缺失", avs.source_id)))?;
        tx.execute(
            "INSERT INTO artifact_version_sources
             (id, artifact_id, version_id, source_id, local_label, label_group, position, anchor_json, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                new_id,
                new_aid,
                new_vid,
                new_sid,
                avs.local_label,
                avs.label_group,
                avs.position,
                avs.anchor_json,
                avs.verification_status,
                avs.created_at,
            ],
        )?;
    }

    // Restore extra metadata: mentions, brand, dependencies, instructions, tags, context, annotations.
    for mention in &bundle.message_mentions {
        let new_conv = id_map
            .get(&mention.conversation_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：提及引用的会话 {} 缺失", mention.conversation_id)))?;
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
                remap_id(&mention.id, &mut id_map, exists),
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
                remap_id(&dep.id, &mut id_map, exists),
                new_src,
                new_dst,
                new_pinned,
                if dep.stale { 1i64 } else { 0i64 },
                dep.created_at,
            ],
        )?;
    }

    for proposal in &bundle.artifact_edit_proposals {
        let new_pid = remap_id(&proposal.id, &mut id_map, exists);
        let new_cid = id_map
            .get(&proposal.conversation_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：编辑提案引用的会话 {} 缺失", proposal.conversation_id)))?;
        let new_aid = id_map
            .get(&proposal.artifact_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：编辑提案引用的作品 {} 缺失", proposal.artifact_id)))?;
        let new_base = id_map
            .get(&proposal.base_version_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：编辑提案引用的基础版本 {} 缺失", proposal.base_version_id)))?;
        let new_result = proposal
            .result_version_id
            .as_deref()
            .and_then(|vid| id_map.get(vid).cloned());
        let target_json = remap_json_text(&proposal.target_json, &id_map);
        tx.execute(
            "INSERT INTO artifact_edit_proposals
             (id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
              original_fragment, proposed_fragment, proposed_title, change_summary, request_id,
              call_id, status, result_version_id, created_at, resolved_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                new_pid,
                new_cid,
                new_aid,
                new_base,
                target_json,
                proposal.original_hash,
                proposal.original_fragment,
                proposal.proposed_fragment,
                proposal.proposed_title,
                proposal.change_summary,
                proposal.request_id,
                proposal.call_id,
                proposal.status,
                new_result,
                proposal.created_at,
                proposal.resolved_at,
            ],
        )?;
    }

    for tag in &bundle.conversation_tags {
        let new_cid = remap_id(&tag.conversation_id, &mut id_map, exists);
        tx.execute(
            "INSERT OR IGNORE INTO conversation_tags (conversation_id, tag, created_at)
             VALUES (?1, ?2, ?3)",
            params![new_cid, tag.tag, tag.created_at],
        )?;
    }
    for item in &bundle.context_items {
        let new_cid = remap_id(&item.conversation_id, &mut id_map, exists);
        tx.execute(
            "INSERT OR REPLACE INTO conversation_context_items
             (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                remap_id(&item.id, &mut id_map, exists),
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
        let new_cid = remap_id(&summary.conversation_id, &mut id_map, exists);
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
        let new_cid = remap_id(&ann.conversation_id, &mut id_map, exists);
        let Some(new_aid) = id_map.get(&ann.artifact_id).cloned() else {
            continue;
        };
        let new_base = id_map
            .get(&ann.base_version_id)
            .cloned()
            .unwrap_or_else(|| ann.base_version_id.clone());
        let new_proposal = ann
            .proposal_id
            .as_deref()
            .and_then(|pid| id_map.get(pid).cloned());
        tx.execute(
            "INSERT OR REPLACE INTO artifact_region_annotations
             (id, conversation_id, artifact_id, base_version_id, region_json, note, proposal_id, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                remap_id(&ann.id, &mut id_map, exists),
                new_cid,
                new_aid,
                new_base,
                ann.region_json,
                ann.note,
                new_proposal,
                ann.status,
                ann.created_at,
            ],
        )?;
    }

    // Restore project_boards (F01/F05) with node ref IDs remapped.
    if let Some(ref board) = bundle.board {
        let remapped_nodes = remap_json_text(&board.nodes_json, &id_map);
        let remapped_edges = remap_json_text(&board.edges_json, &id_map);
        tx.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                new_project_id,
                remapped_nodes,
                remapped_edges,
                board.transform_json,
                board.updated_at,
            ],
        )?;
    }

    // Restore project_workflows & workflow_runs (F03/F05) with run JSON references remapped.
    for wf in &bundle.workflows {
        let new_wf_id = remap_id(&wf.id, &mut id_map, exists);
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
    for run in &bundle.workflow_runs {
        let new_run_id = remap_id(&run.run_id, &mut id_map, exists);
        let new_workflow_id = id_map
            .get(&run.workflow_id)
            .cloned()
            .ok_or_else(|| AppError::invalid(format!("迁移包损坏：工作流运行引用的流程 {} 缺失", run.workflow_id)))?;
        let input_refs_json = remap_json_text(&run.input_refs_json, &id_map);
        let param_values_json = remap_json_text(&run.param_values_json, &id_map);
        let outputs_json = remap_json_text(&run.outputs_json, &id_map);
        tx.execute(
            "INSERT INTO workflow_runs
             (run_id, workflow_id, input_refs_json, param_values_json, status,
              completed_step_ids_json, checkpoint, outputs_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                new_run_id,
                new_workflow_id,
                input_refs_json,
                param_values_json,
                run.status,
                run.completed_step_ids_json,
                run.checkpoint,
                outputs_json,
                run.created_at,
                run.updated_at,
            ],
        )?;
    }

    // Two-phase commit: materialize all files first, then commit DB. If either fails, compensate.
    pending_files.materialize()?;
    if let Err(e) = tx.commit() {
        pending_files.rollback();
        return Err(e.into());
    }
    pending_files.finalize();

    Ok(ProjectTransferImportResult {
        manifest,
        id_map,
        imported_project_id: new_project_id,
        remapped_for_collision: exists,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use sha2::{Digest as _, Sha256};

    fn sha_hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-xfer-{label}-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn table_counts(conn: &Connection) -> Vec<(String, i64)> {
        [
            "projects",
            "project_instruction_revisions",
            "conversations",
            "messages",
            "artifacts",
            "artifact_versions",
            "assets",
            "project_assets",
            "message_assets",
            "source_snapshots",
            "research_runs",
            "search_batches",
            "message_sources",
            "artifact_version_sources",
            "artifact_edit_proposals",
            "workflow_runs",
            "project_workflows",
            "project_boards",
        ]
        .into_iter()
        .map(|t| {
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap();
            (t.to_owned(), n)
        })
        .collect()
    }

    fn read_zip_entries(zip: &Path) -> BTreeMap<String, Vec<u8>> {
        let stage = std::env::temp_dir().join(format!("mc-xfer-unzip-{}", repo::new_id()));
        let entries = extract_zip_archive(zip, &stage, ArchiveLimits::default()).unwrap();
        let mut out = BTreeMap::new();
        for entry in entries {
            let bytes = std::fs::read(stage.join(&entry.path)).unwrap();
            out.insert(entry.path, bytes);
        }
        let _ = std::fs::remove_dir_all(&stage);
        out
    }

    fn write_zip_entries(zip: &Path, entries: &BTreeMap<String, Vec<u8>>) {
        let mut archive = BTreeMap::new();
        for (k, v) in entries {
            archive.insert(k.clone(), ArchiveSource::Bytes(v.clone()));
        }
        crate::backup::archive::write_zip_archive(zip, &archive, ArchiveLimits::default()).unwrap();
    }

    fn write_zip_with_project_json(
        zip: &Path,
        entries: &BTreeMap<String, Vec<u8>>,
        project: &Value,
    ) {
        let mut out = entries.clone();
        let project_bytes = serde_json::to_vec_pretty(project).unwrap();
        let mut manifest: ProjectTransferManifest =
            serde_json::from_slice(out.get("manifest.json").unwrap()).unwrap();
        manifest
            .checksums
            .insert("project.json".into(), sha256_bytes(&project_bytes));
        out.insert("project.json".into(), project_bytes);
        out.insert(
            "manifest.json".into(),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        );
        write_zip_entries(zip, &out);
    }

    struct Fixture {
        project_id: String,
        conv_archived: String,
        conv_deleted: String,
        msg_parent: String,
        msg: String,
        art: String,
        ver1: String,
        ver2: String,
        branch_id: String,
        rev2: String,
        asset_id: String,
        asset_rel: String,
        asset_sha: String,
        asset_bytes: Vec<u8>,
        disk_bytes: Vec<u8>,
        snap0: String,
        snap1: String,
        research_run: String,
        batch1: String,
        batch2: String,
        workflow: String,
        workflow_run: String,
        proposal: String,
        annotation: String,
        message_source: String,
        version_source: String,
    }

    fn seed_full_project(conn: &Connection, dir: &Path) -> Fixture {
        let project_id = repo::new_id();
        let conv_archived = repo::new_id();
        let conv_deleted = repo::new_id();
        let msg_parent = repo::new_id();
        let msg = repo::new_id();
        let art = repo::new_id();
        let ver1 = repo::new_id();
        let ver2 = repo::new_id();
        let branch_id = repo::new_id();
        let rev1 = repo::new_id();
        let rev2 = repo::new_id();
        let asset_id = repo::new_id();
        let snap0 = repo::new_id();
        let snap1 = repo::new_id();
        let research_run = repo::new_id();
        let batch1 = repo::new_id();
        let batch2 = repo::new_id();
        let workflow = repo::new_id();
        let workflow_run = repo::new_id();
        let proposal = repo::new_id();
        let annotation = repo::new_id();
        let message_source = repo::new_id();
        let version_source = repo::new_id();
        let project_msg_asset = repo::new_id();

        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES (?1, '完整迁移项目', '项目描述', 'sparkles', 0, 10, 20)",
            [&project_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_instruction_revisions (id, project_id, revision, content, created_at)
             VALUES (?1, ?2, 1, '旧指令', 11)",
            params![&rev1, &project_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_instruction_revisions (id, project_id, revision, content, created_at)
             VALUES (?1, ?2, 2, '当前项目指令', 12)",
            params![&rev2, &project_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE projects SET current_instruction_revision_id = ?1, style_override_json = '{\"preset\":\"editorial\"}' WHERE id = ?2",
            params![&rev2, &project_id],
        )
        .unwrap();

        // Archived conversation with prompt/preferences.
        conn.execute(
            "INSERT INTO conversations
             (id, title, project_id, created_at, updated_at, system_prompt_mode, system_prompt_override,
              context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled,
              archived, archived_at, deleted_at, original_project_id)
             VALUES (?1, '归档会话', ?2, 100, 101, 'replace', '自定义系统提示', 64000, 'model-x', 'allow', 0, 1, 555, NULL, NULL)",
            params![&conv_archived, &project_id],
        )
        .unwrap();
        // Trashed conversation state must survive.
        conn.execute(
            "INSERT INTO conversations
             (id, title, project_id, created_at, updated_at, archived, archived_at, deleted_at, original_project_id)
             VALUES (?1, '回收站会话', ?2, 200, 201, 0, NULL, 666, ?2)",
            params![&conv_deleted, &project_id],
        )
        .unwrap();

        let blocks_json =
            r#"[{"kind":"thinking","text":"推理块"},{"kind":"toolCall","toolCallId":"tc-1"}]"#.to_owned();
        let tool_calls_json = r#"[{"id":"tc-1","name":"artifact.create"}]"#.to_owned();
        let usage_json = r#"{"inputTokens":10,"outputTokens":20,"durationMs":5}"#.to_owned();
        let sources_json = r#"[{"title":"来源A","url":"https://example.com"}]"#.to_owned();
        let error_json = r#"{"code":"provider","message":"中断"}"#.to_owned();
        let edit_target_json = r#"{"artifactId":"a","note":"target"}"#.to_owned();

        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
             VALUES (?1, ?2, 'user', '父消息', 'done', 30)",
            params![&msg_parent, &conv_archived],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages
             (id, conversation_id, role, content, status, parent_message_id, variant_id, favorite,
              created_at, blocks, tool_calls, reasoning_content, usage, error, model_id, sources,
              project_instruction_revision_id, project_instruction_revision, edit_target_json)
             VALUES (?1, ?2, 'assistant', '带完整元数据的回复', 'error', ?3, 'variant-b', 1,
                     31, ?4, ?5, '思考过程', ?6, ?7, 'model-x', ?8, ?9, 2, ?10)",
            params![
                &msg,
                &conv_archived,
                &msg_parent,
                &blocks_json,
                &tool_calls_json,
                &usage_json,
                &error_json,
                &sources_json,
                &rev2,
                &edit_target_json,
            ],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', '完整作品', NULL, 40, 50)",
            params![&art, &conv_archived],
        )
        .unwrap();
        let v1_content = "# v1";
        conn.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256,
              created_at, request_id, tool_call_id, call_hash, title, change_summary,
              reverted_from_version_id, label, milestone, branch_id, copied_from_artifact_id,
              copied_from_version_id, copied_from_conversation_id, edit_target_json)
             VALUES (?1, ?2, NULL, 'user', ?3, 'md', ?4, NULL, ?5, 41, 'req-1', 'call-1', 'hash-1',
                     'V1', '初始版本', NULL, 'L1', 1, ?6, NULL, NULL, NULL, NULL)",
            params![&ver1, &art, &msg_parent, v1_content, sha_hex(v1_content.as_bytes()), &branch_id],
        )
        .unwrap();
        let disk_bytes = b"# v2 disk-backed artifact content\n".to_vec();
        let disk_rel = format!("artifacts/{art}/{ver2}.content");
        std::fs::create_dir_all(dir.join(format!("artifacts/{art}"))).unwrap();
        std::fs::write(dir.join(&disk_rel), &disk_bytes).unwrap();
        let disk_sha = sha_hex(&disk_bytes);
        conn.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256,
              created_at, request_id, tool_call_id, call_hash, title, change_summary,
              reverted_from_version_id, label, milestone, branch_id, copied_from_artifact_id,
              copied_from_version_id, copied_from_conversation_id, edit_target_json)
             VALUES (?1, ?2, ?3, 'agent', ?4, NULL, NULL, ?5, ?6, 42, 'req-2', 'call-2', 'hash-2',
                     'V2', '磁盘版本', ?7, 'L2', 0, ?8, ?9, ?10, ?11, ?12)",
            params![
                &ver2,
                &art,
                &ver1,
                &msg,
                &disk_rel,
                &disk_sha,
                &ver1,
                &branch_id,
                &art,
                &ver1,
                &conv_archived,
                &edit_target_json,
            ],
        )
        .unwrap();
        conn.execute(
            "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
            params![&ver2, &art],
        )
        .unwrap();

        // Asset + object file.
        let asset_bytes = b"full fidelity asset bytes".to_vec();
        let asset_sha = sha_hex(&asset_bytes);
        let asset_rel = format!(
            "attachments/objects/{}/{}/{}.bin",
            &asset_sha[0..2],
            &asset_sha[2..4],
            asset_sha
        );
        std::fs::create_dir_all(dir.join(&asset_rel).parent().unwrap()).unwrap();
        std::fs::write(dir.join(&asset_rel), &asset_bytes).unwrap();
        conn.execute(
            "INSERT INTO assets
             (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status,
              parse_error, meta_json, ref_count, confirmed, created_at, updated_at)
             VALUES (?1, ?2, 'logo.bin', 'image', 'image/png', ?3, ?4, 'parsed', 'warning-text',
                     '{\"width\":320}', 0, 1, 60, 61)",
            params![&asset_id, &asset_sha, asset_bytes.len() as i64, &asset_rel],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_assets
             (project_id, asset_id, display_name, selected_slice_json, selected_for_context, added_at)
             VALUES (?1, ?2, 'Logo', '{\"page\":2,\"range\":\"A1:B2\"}', 1, 62)",
            params![&project_id, &asset_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
             VALUES (?1, ?2, ?3, '附件一', '{\"slice\":1}', 1, 63)",
            params![&project_msg_asset, &msg, &asset_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
             VALUES (?1, '{\"primary\":\"#123456\"}', '[\"Inter\"]', ?2, 64)",
            params![&project_id, serde_json::to_string(&vec![&asset_id]).unwrap()],
        )
        .unwrap();

        // Research run + search batches (including reused_from self-reference).
        conn.execute(
            "INSERT INTO research_runs
             (id, conversation_id, request_id, goal, subquestions_json, expected_output, mode,
              allowed_provider_id, allowed_provider_name, allowed_provider_kind,
              allowed_provider_revision, stage, budget_limit, budget_used, turn_cap,
              current_turn, reconfirm_required, error_kind, error_message, created_at, updated_at)
             VALUES (?1, ?2, 'rreq-1', '研究目标', '[\"子问题\"]', '报告', 'manual',
                     'prov-1', 'Provider One', 'tavily', 3, 'completed', 4, 2, 2, 1, 1,
                     NULL, NULL, 70, 71)",
            params![&research_run, &conv_archived],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO search_batches
             (id, run_id, seq, turn_index, call_id, query_hash, query_text, filters_json,
              provider_id, provider_name, provider_kind, provider_revision, status,
              counted_toward_budget, reused_from_batch_id, duration_ms, error_kind, error_message,
              result_count, created_at, completed_at)
             VALUES (?1, ?2, 1, 1, 'call-s1', 'qh1', '查询一', '{\"k\":1}',
                     'prov-1', 'Provider One', 'tavily', 3, 'completed', 1, NULL, 12, NULL, NULL, 3, 72, 73)",
            params![&batch1, &research_run],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO search_batches
             (id, run_id, seq, turn_index, call_id, query_hash, query_text, filters_json,
              provider_id, provider_name, provider_kind, provider_revision, status,
              counted_toward_budget, reused_from_batch_id, duration_ms, error_kind, error_message,
              result_count, created_at, completed_at)
             VALUES (?1, ?2, 2, 2, 'call-s2', 'qh2', '查询二', '{}',
                     'prov-1', 'Provider One', 'tavily', 3, 'reused', 0, ?3, 0, NULL, NULL, 1, 74, 75)",
            params![&batch2, &research_run, &batch1],
        )
        .unwrap();

        // Source snapshots: snap0 referenced only transitively via duplicate/republication.
        conn.execute(
            "INSERT INTO source_snapshots
             (id, kind, origin_key, title, safe_url, canonical_url, domain, retrieved_at, published_at,
              provider_id, provider_display_name, provider_kind, batch_id, run_id, query_text,
              snippet, snippet_basis, supports_facts, asset_id, asset_sha256, asset_name,
              locator_json, warnings_json, duplicate_of_source_id, republication_of_source_id, created_at)
             VALUES (?1, 'manual', 'origin-0', '根来源', NULL, NULL, NULL, 80, NULL,
                     NULL, NULL, NULL, NULL, NULL, NULL,
                     '手工摘录', 'manualEntry', 1, NULL, NULL, NULL, NULL, '[]', NULL, NULL, 81)",
            [&snap0],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots
             (id, kind, origin_key, title, safe_url, canonical_url, domain, retrieved_at, published_at,
              provider_id, provider_display_name, provider_kind, batch_id, run_id, query_text,
              snippet, snippet_basis, supports_facts, asset_id, asset_sha256, asset_name,
              locator_json, warnings_json, duplicate_of_source_id, republication_of_source_id, created_at)
             VALUES (?1, 'web', 'origin-1', '完整来源', 'https://example.com/safe', 'https://example.com/a',
                     'example.com', 90, '2026-01-02', 'prov-1', 'Provider One', 'tavily', ?2, ?3,
                     '查询词', '来源摘录', 'searchSnippet', 1, ?4, ?5, 'logo.bin',
                     '{\"line\":3,\"char\":9}', '[\"warn-1\",\"warn-2\"]', ?6, ?6, 91)",
            params![
                &snap1,
                &batch2,
                &research_run,
                &asset_id,
                &asset_sha,
                &snap0,
            ],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO message_sources
             (id, message_id, source_id, local_label, label_group, position, anchor_json, created_at)
             VALUES (?1, ?2, ?3, '1', 'manual', 0, '{\"start\":5,\"end\":9}', 92)",
            params![&message_source, &msg, &snap1],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_version_sources
             (id, artifact_id, version_id, source_id, local_label, label_group, position, anchor_json, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, '1', 'manual', 1, '{\"from\":1,\"to\":4}', 'verified', 93)",
            params![&version_source, &art, &ver2, &snap1],
        )
        .unwrap();

        // Proposal + annotation linked to the proposal.
        conn.execute(
            "INSERT INTO artifact_edit_proposals
             (id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
              original_fragment, proposed_fragment, proposed_title, change_summary, request_id,
              call_id, status, result_version_id, created_at, resolved_at)
             VALUES (?1, ?2, ?3, ?4, '{\"kind\":\"replace\"}', 'orig-hash', '旧片段', '新片段',
                     '新标题', '修改摘要', 'preq-1', 'pcall-1', 'applied', ?5, 94, 95)",
            params![&proposal, &conv_archived, &art, &ver1, &ver2],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_region_annotations
             (id, conversation_id, artifact_id, base_version_id, region_json, note, proposal_id, status, created_at)
             VALUES (?1, ?2, ?3, ?4, '{\"x\":1,\"y\":2,\"width\":10,\"height\":20}', '区域批注', ?5, 'open', 96)",
            params![&annotation, &conv_archived, &art, &ver1, &proposal],
        )
        .unwrap();

        // Workflow + run whose JSON references artifact, version, and conversation IDs.
        let steps_json = r#"[{"id":"s1","title":"生成步骤","toolName":"artifact.create"}]"#;
        conn.execute(
            "INSERT INTO project_workflows (id, project_id, name, steps_json, params_json, created_at, updated_at)
             VALUES (?1, ?2, '完整流程', ?3, '[]', 97, 98)",
            params![&workflow, &project_id, steps_json],
        )
        .unwrap();
        let input_refs_json = serde_json::to_string(&vec![
            format!("conversation:{conv_archived}"),
            art.clone(),
        ])
        .unwrap();
        let param_values_json = serde_json::to_string(&serde_json::json!({
            "conversationId": conv_archived,
            "topic": "launch"
        }))
        .unwrap();
        let outputs_json = serde_json::to_string(&serde_json::json!({
            "runId": workflow_run,
            "inputRefs": [format!("conversation:{conv_archived}"), art],
            "steps": [{
                "stepId": "s1",
                "outputArtifactId": art,
                "outputVersionId": ver2
            }]
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO workflow_runs
             (run_id, workflow_id, input_refs_json, param_values_json, status,
              completed_step_ids_json, checkpoint, outputs_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'completed', '[\"s1\"]', 's1', ?5, 99, 100)",
            params![
                &workflow_run,
                &workflow,
                &input_refs_json,
                &param_values_json,
                &outputs_json
            ],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
             VALUES (?1, ?2, '[]', '{\"x\":1,\"y\":2,\"scale\":1}', 101)",
            params![
                &project_id,
                serde_json::to_string(&serde_json::json!([{
                    "id": "n1",
                    "kind": "artifact",
                    "label": "作品节点",
                    "x": 0,
                    "y": 0,
                    "width": 120,
                    "height": 80,
                    "refId": art
                }]))
                .unwrap()
            ],
        )
        .unwrap();

        Fixture {
            project_id,
            conv_archived,
            conv_deleted,
            msg_parent,
            msg,
            art,
            ver1,
            ver2,
            branch_id,
            rev2,
            asset_id,
            asset_rel,
            asset_sha,
            asset_bytes,
            disk_bytes,
            snap0,
            snap1,
            research_run,
            batch1,
            batch2,
            workflow,
            workflow_run,
            proposal,
            annotation,
            message_source,
            version_source,
        }
    }

    #[test]
    fn roundtrip_preserves_new_fields_tables_state_and_remaps_all_ids() {
        let conn = crate::repo::test_conn();
        let src_dir = temp_dir("full-src");
        let fx = seed_full_project(&conn, &src_dir);

        let zip = src_dir.join("full.museproject.zip");
        let manifest = export_project_transfer_with_data_dir(
            &conn,
            &src_dir,
            &fx.project_id,
            zip.to_str().unwrap(),
            true,
        )
        .unwrap();
        assert!(manifest.checksums.keys().any(|k| k.starts_with("blobs/artifact-")));
        assert!(manifest.checksums.keys().any(|k| k.starts_with("blobs/asset-")));
        assert_eq!(manifest.counts.get("workflowRuns"), Some(&1));
        assert_eq!(manifest.counts.get("proposals"), Some(&1));
        assert!(inspect_project_transfer(&zip).is_ok());

        // 1) Fresh DB + fresh data dir roundtrip: verify every field, table, state, and file.
        let fresh = crate::repo::test_conn();
        let fresh_dir = temp_dir("full-fresh");
        let imp = import_project_transfer_with_data_dir(&fresh, &fresh_dir, &zip).unwrap();
        assert!(!imp.remapped_for_collision);
        assert_eq!(imp.imported_project_id, fx.project_id);
        let map = &imp.id_map;

        let (cur_rev, style): (Option<String>, Option<String>) = fresh
            .query_row(
                "SELECT current_instruction_revision_id, style_override_json FROM projects WHERE id = ?1",
                [&imp.imported_project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(cur_rev.as_deref(), Some(map[&fx.rev2].as_str()));
        assert_eq!(style.as_deref(), Some("{\"preset\":\"editorial\"}"));

        let (archived, archived_at, deleted_at, orig_proj, sys_mode, sys_override, budget, model_pref, approval, web_search): (
            i64, Option<i64>, Option<i64>, Option<String>, String, Option<String>, Option<i64>, Option<String>, String, i64,
        ) = fresh
            .query_row(
                "SELECT archived, archived_at, deleted_at, original_project_id, system_prompt_mode,
                        system_prompt_override, context_budget_tokens, preferred_model_id,
                        tool_approval_policy, web_search_enabled
                 FROM conversations WHERE id = ?1",
                [&fx.conv_archived],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(archived, 1);
        assert_eq!(archived_at, Some(555));
        assert_eq!(deleted_at, None);
        assert_eq!(orig_proj, None);
        assert_eq!(sys_mode, "replace");
        assert_eq!(sys_override.as_deref(), Some("自定义系统提示"));
        assert_eq!(budget, Some(64000));
        assert_eq!(model_pref.as_deref(), Some("model-x"));
        assert_eq!(approval, "allow");
        assert_eq!(web_search, 0);

        let (del_at, del_orig): (Option<i64>, Option<String>) = fresh
            .query_row(
                "SELECT deleted_at, original_project_id FROM conversations WHERE id = ?1",
                [&fx.conv_deleted],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(del_at, Some(666));
        assert_eq!(del_orig.as_deref(), Some(imp.imported_project_id.as_str()));

        let (parent, variant, fav, blocks, tool_calls, reasoning, usage, error, model, sources, instr_id, instr_rev, edit_target): (
            Option<String>, Option<String>, i64, Option<String>, Option<String>, Option<String>,
            Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>, Option<String>,
        ) = fresh
            .query_row(
                "SELECT parent_message_id, variant_id, favorite, blocks, tool_calls, reasoning_content,
                        usage, error, model_id, sources, project_instruction_revision_id,
                        project_instruction_revision, edit_target_json
                 FROM messages WHERE id = ?1",
                [&fx.msg],
                |r| {
                    Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
                        r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(parent.as_deref(), Some(fx.msg_parent.as_str()));
        assert_eq!(variant.as_deref(), Some("variant-b"));
        assert_eq!(fav, 1);
        assert_eq!(blocks.as_deref(), Some(r#"[{"kind":"thinking","text":"推理块"},{"kind":"toolCall","toolCallId":"tc-1"}]"#));
        assert_eq!(tool_calls.as_deref(), Some(r#"[{"id":"tc-1","name":"artifact.create"}]"#));
        assert_eq!(reasoning.as_deref(), Some("思考过程"));
        assert!(usage.unwrap().contains("inputTokens"));
        assert!(error.unwrap().contains("provider"));
        assert_eq!(model.as_deref(), Some("model-x"));
        assert!(sources.unwrap().contains("来源A"));
        assert_eq!(instr_id.as_deref(), Some(map[&fx.rev2].as_str()));
        assert_eq!(instr_rev, Some(2));
        assert!(edit_target.unwrap().contains("target"));

        let (v2_parent, v2_reverted, v2_branch, v2_label, v2_milestone, v2_file_path, v2_req, v2_tool, v2_copied_art, v2_copied_ver, v2_copied_conv, v2_edit): (
            Option<String>, Option<String>, Option<String>, Option<String>, i64, Option<String>,
            Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>,
        ) = fresh
            .query_row(
                "SELECT parent_id, reverted_from_version_id, branch_id, label, milestone, file_path,
                        request_id, tool_call_id, copied_from_artifact_id, copied_from_version_id,
                        copied_from_conversation_id, edit_target_json
                 FROM artifact_versions WHERE id = ?1",
                [&fx.ver2],
                |r| {
                    Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
                        r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(v2_parent.as_deref(), Some(fx.ver1.as_str()));
        assert_eq!(v2_reverted.as_deref(), Some(fx.ver1.as_str()));
        assert_eq!(v2_branch.as_deref(), Some(fx.branch_id.as_str()));
        assert_eq!(v2_label.as_deref(), Some("L2"));
        assert_eq!(v2_milestone, 0);
        let rel = v2_file_path.unwrap();
        assert_eq!(std::fs::read(fresh_dir.join(&rel)).unwrap(), fx.disk_bytes);
        assert_eq!(v2_req.as_deref(), Some("req-2"));
        assert_eq!(v2_tool.as_deref(), Some("call-2"));
        assert_eq!(v2_copied_art.as_deref(), Some(fx.art.as_str()));
        assert_eq!(v2_copied_ver.as_deref(), Some(fx.ver1.as_str()));
        assert_eq!(v2_copied_conv.as_deref(), Some(fx.conv_archived.as_str()));
        assert!(v2_edit.unwrap().contains("target"));

        let (asset_sha, asset_parse_error, asset_meta): (String, Option<String>, Option<String>) = fresh
            .query_row(
                "SELECT sha256, parse_error, meta_json FROM assets WHERE id = ?1",
                [&fx.asset_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(asset_sha, fx.asset_sha);
        assert_eq!(asset_parse_error.as_deref(), Some("warning-text"));
        assert_eq!(asset_meta.as_deref(), Some("{\"width\":320}"));
        assert_eq!(std::fs::read(fresh_dir.join(&fx.asset_rel)).unwrap(), fx.asset_bytes);

        let slice_json: Option<String> = fresh
            .query_row(
                "SELECT selected_slice_json FROM project_assets WHERE project_id = ?1 AND asset_id = ?2",
                params![&imp.imported_project_id, &fx.asset_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(slice_json.as_deref(), Some("{\"page\":2,\"range\":\"A1:B2\"}"));

        let (ms_anchor, avs_anchor, avs_ver): (Option<String>, Option<String>, String) = fresh
            .query_row(
                "SELECT (SELECT anchor_json FROM message_sources WHERE id = ?1),
                        (SELECT anchor_json FROM artifact_version_sources WHERE id = ?2),
                        (SELECT version_id FROM artifact_version_sources WHERE id = ?2)",
                params![&fx.message_source, &fx.version_source],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(ms_anchor.as_deref(), Some("{\"start\":5,\"end\":9}"));
        assert_eq!(avs_anchor.as_deref(), Some("{\"from\":1,\"to\":4}"));
        assert_eq!(avs_ver, fx.ver2);

        let (prop_conv, prop_art, prop_base, prop_result, prop_status, prop_title): (
            String, String, String, Option<String>, String, Option<String>,
        ) = fresh
            .query_row(
                "SELECT conversation_id, artifact_id, base_version_id, result_version_id, status, proposed_title
                 FROM artifact_edit_proposals WHERE id = ?1",
                [&fx.proposal],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(prop_conv, fx.conv_archived);
        assert_eq!(prop_art, fx.art);
        assert_eq!(prop_base, fx.ver1);
        assert_eq!(prop_result.as_deref(), Some(fx.ver2.as_str()));
        assert_eq!(prop_status, "applied");
        assert_eq!(prop_title.as_deref(), Some("新标题"));
        let (ann_prop, ann_base): (Option<String>, String) = fresh
            .query_row(
                "SELECT proposal_id, base_version_id FROM artifact_region_annotations WHERE id = ?1",
                [&fx.annotation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(ann_prop.as_deref(), Some(fx.proposal.as_str()));
        assert_eq!(ann_base, fx.ver1);

        let (snap_kind, origin, provider, provider_name, provider_kind, batch, run, query_text, asset_id, asset_sha, asset_name, locator, warnings, dup, rep): (
            String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>,
            Option<String>, Option<String>, Option<String>, Option<String>, Option<String>,
            Option<String>, String, Option<String>, Option<String>,
        ) = fresh
            .query_row(
                "SELECT kind, origin_key, provider_id, provider_display_name, provider_kind, batch_id,
                        run_id, query_text, asset_id, asset_sha256, asset_name, locator_json,
                        warnings_json, duplicate_of_source_id, republication_of_source_id
                 FROM source_snapshots WHERE id = ?1",
                [&fx.snap1],
                |r| {
                    Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
                        r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?,
                        r.get(13)?, r.get(14)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(snap_kind, "web");
        assert_eq!(origin.as_deref(), Some("origin-1"));
        assert_eq!(provider.as_deref(), Some("prov-1"));
        assert_eq!(provider_name.as_deref(), Some("Provider One"));
        assert_eq!(provider_kind.as_deref(), Some("tavily"));
        assert_eq!(batch.as_deref(), Some(fx.batch2.as_str()));
        assert_eq!(run.as_deref(), Some(fx.research_run.as_str()));
        assert_eq!(query_text.as_deref(), Some("查询词"));
        assert_eq!(asset_id.as_deref(), Some(fx.asset_id.as_str()));
        assert_eq!(asset_sha.as_deref(), Some(fx.asset_sha.as_str()));
        assert_eq!(asset_name.as_deref(), Some("logo.bin"));
        assert_eq!(locator.as_deref(), Some("{\"line\":3,\"char\":9}"));
        assert_eq!(warnings, "[\"warn-1\",\"warn-2\"]");
        assert_eq!(dup.as_deref(), Some(fx.snap0.as_str()));
        assert_eq!(rep.as_deref(), Some(fx.snap0.as_str()));
        let snap0_title: String = fresh
            .query_row("SELECT title FROM source_snapshots WHERE id = ?1", [&fx.snap0], |r| r.get(0))
            .unwrap();
        assert_eq!(snap0_title, "根来源");

        let (run_goal, run_mode, run_stage, run_budget, run_reconfirm): (String, String, String, i64, i64) = fresh
            .query_row(
                "SELECT goal, mode, stage, budget_limit, reconfirm_required FROM research_runs WHERE id = ?1",
                [&fx.research_run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(run_goal, "研究目标");
        assert_eq!(run_mode, "manual");
        assert_eq!(run_stage, "completed");
        assert_eq!(run_budget, 4);
        assert_eq!(run_reconfirm, 1);
        let (reused_from, batch2_seq): (Option<String>, i64) = fresh
            .query_row(
                "SELECT reused_from_batch_id, seq FROM search_batches WHERE id = ?1",
                [&fx.batch2],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(reused_from.as_deref(), Some(fx.batch1.as_str()));
        assert_eq!(batch2_seq, 2);

        let (wf_input, wf_params, wf_outputs): (String, String, String) = fresh
            .query_row(
                "SELECT input_refs_json, param_values_json, outputs_json FROM workflow_runs WHERE run_id = ?1",
                [&fx.workflow_run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let input_vals: Vec<String> = serde_json::from_str(&wf_input).unwrap();
        assert_eq!(
            input_vals,
            vec![format!("conversation:{}", fx.conv_archived), fx.art.clone()]
        );
        let params_val: Value = serde_json::from_str(&wf_params).unwrap();
        assert_eq!(params_val["conversationId"], fx.conv_archived.as_str());
        let outputs_val: Value = serde_json::from_str(&wf_outputs).unwrap();
        assert_eq!(outputs_val["steps"][0]["outputArtifactId"], fx.art.as_str());
        assert_eq!(outputs_val["steps"][0]["outputVersionId"], fx.ver2.as_str());

        let nodes_json: String = fresh
            .query_row(
                "SELECT nodes_json FROM project_boards WHERE project_id = ?1",
                [&imp.imported_project_id],
                |r| r.get(0),
            )
            .unwrap();
        let nodes: Value = serde_json::from_str(&nodes_json).unwrap();
        assert_eq!(nodes[0]["refId"], fx.art.as_str());

        // 2) Same-DB collision import: verify clean ID remapping for parents, branches, proposals,
        //    workflow runs, source provenance, conversation state, and materialized disk blob.
        let collision = import_project_transfer_with_data_dir(&conn, &src_dir, &zip).unwrap();
        assert!(collision.remapped_for_collision);
        let cpid = collision.imported_project_id.clone();
        assert_ne!(cpid, fx.project_id);
        let cmap = &collision.id_map;
        let new_conv = cmap[&fx.conv_archived].clone();
        let new_conv_deleted = cmap[&fx.conv_deleted].clone();
        let new_msg = cmap[&fx.msg].clone();
        let new_art = cmap[&fx.art].clone();
        let new_ver1 = cmap[&fx.ver1].clone();
        let new_ver2 = cmap[&fx.ver2].clone();
        let new_branch = cmap[&fx.branch_id].clone();
        let new_rev2 = cmap[&fx.rev2].clone();
        let new_snap1 = cmap[&fx.snap1].clone();
        let new_snap0 = cmap[&fx.snap0].clone();
        let new_run_id = cmap[&fx.workflow_run].clone();
        let new_wf_id = cmap[&fx.workflow].clone();
        let new_proposal = cmap[&fx.proposal].clone();
        assert_ne!(new_conv, fx.conv_archived);
        assert_ne!(new_art, fx.art);
        assert_ne!(new_ver2, fx.ver2);
        assert_ne!(new_branch, fx.branch_id);
        assert_ne!(new_proposal, fx.proposal);
        assert_ne!(new_run_id, fx.workflow_run);
        assert_ne!(new_wf_id, fx.workflow);
        assert_ne!(new_snap1, fx.snap1);

        let c_cur_rev: Option<String> = conn
            .query_row(
                "SELECT current_instruction_revision_id FROM projects WHERE id = ?1",
                [&cpid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(c_cur_rev.as_deref(), Some(new_rev2.as_str()));
        let (c_del_at, c_orig): (Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT deleted_at, original_project_id FROM conversations WHERE id = ?1",
                [&new_conv_deleted],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(c_del_at, Some(666));
        assert_eq!(c_orig.as_deref(), Some(cpid.as_str()));

        let (c_parent, c_instr, c_blocks): (Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT parent_message_id, project_instruction_revision_id, blocks FROM messages WHERE id = ?1",
                [&new_msg],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(c_parent.as_deref(), Some(cmap[&fx.msg_parent].as_str()));
        assert_eq!(c_instr.as_deref(), Some(new_rev2.as_str()));
        assert!(c_blocks.unwrap().contains("推理块"));

        let (c_parent_v, c_reverted, c_branch, c_copied_art, c_copied_ver, c_copied_conv, c_file_path, c_req): (
            Option<String>, Option<String>, Option<String>, Option<String>, Option<String>,
            Option<String>, Option<String>, Option<String>,
        ) = conn
            .query_row(
                "SELECT parent_id, reverted_from_version_id, branch_id, copied_from_artifact_id,
                        copied_from_version_id, copied_from_conversation_id, file_path, request_id
                 FROM artifact_versions WHERE id = ?1",
                [&new_ver2],
                |r| {
                    Ok((
                        r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(c_parent_v.as_deref(), Some(new_ver1.as_str()));
        assert_eq!(c_reverted.as_deref(), Some(new_ver1.as_str()));
        assert_eq!(c_branch.as_deref(), Some(new_branch.as_str()));
        assert_eq!(c_copied_art.as_deref(), Some(new_art.as_str()));
        assert_eq!(c_copied_ver.as_deref(), Some(new_ver1.as_str()));
        assert_eq!(c_copied_conv.as_deref(), Some(new_conv.as_str()));
        // Collision import clears duplicate tool idempotency pair to avoid unique-index conflicts.
        assert_eq!(c_req, None);
        let c_rel = c_file_path.unwrap();
        assert!(c_rel.contains(&new_art));
        assert!(c_rel.contains(&new_ver2));
        assert_eq!(std::fs::read(src_dir.join(&c_rel)).unwrap(), fx.disk_bytes);

        let (c_prop_art, c_prop_base, c_prop_result, c_ann_prop): (String, String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT (SELECT artifact_id FROM artifact_edit_proposals WHERE id = ?1),
                        (SELECT base_version_id FROM artifact_edit_proposals WHERE id = ?1),
                        (SELECT result_version_id FROM artifact_edit_proposals WHERE id = ?1),
                        (SELECT proposal_id FROM artifact_region_annotations WHERE id = ?2)",
                params![&new_proposal, &cmap[&fx.annotation]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(c_prop_art, new_art);
        assert_eq!(c_prop_base, new_ver1);
        assert_eq!(c_prop_result.as_deref(), Some(new_ver2.as_str()));
        assert_eq!(c_ann_prop.as_deref(), Some(new_proposal.as_str()));

        let (c_wf, c_input, c_params, c_outputs): (String, String, String, String) = conn
            .query_row(
                "SELECT workflow_id, input_refs_json, param_values_json, outputs_json
                 FROM workflow_runs WHERE run_id = ?1",
                [&new_run_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(c_wf, new_wf_id);
        let c_input_vals: Vec<String> = serde_json::from_str(&c_input).unwrap();
        assert_eq!(
            c_input_vals,
            vec![format!("conversation:{new_conv}"), new_art.clone()]
        );
        let c_params_val: Value = serde_json::from_str(&c_params).unwrap();
        assert_eq!(c_params_val["conversationId"], new_conv.as_str());
        let c_outputs_val: Value = serde_json::from_str(&c_outputs).unwrap();
        assert_eq!(c_outputs_val["steps"][0]["outputArtifactId"], new_art.as_str());
        assert_eq!(c_outputs_val["steps"][0]["outputVersionId"], new_ver2.as_str());
        assert_eq!(c_outputs_val["inputRefs"][0], format!("conversation:{new_conv}"));
        assert_eq!(c_outputs_val["runId"], new_run_id.as_str());

        let (c_snap_batch, c_snap_run, c_snap_dup, c_snap_rep, c_snap_asset): (
            Option<String>, Option<String>, Option<String>, Option<String>, Option<String>,
        ) = conn
            .query_row(
                "SELECT batch_id, run_id, duplicate_of_source_id, republication_of_source_id, asset_id
                 FROM source_snapshots WHERE id = ?1",
                [&new_snap1],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(c_snap_batch.as_deref(), Some(cmap[&fx.batch2].as_str()));
        assert_eq!(c_snap_run.as_deref(), Some(cmap[&fx.research_run].as_str()));
        assert_eq!(c_snap_dup.as_deref(), Some(new_snap0.as_str()));
        assert_eq!(c_snap_rep.as_deref(), Some(new_snap0.as_str()));
        // Existing asset deduplicated by sha256 maps to existing row.
        assert_eq!(c_snap_asset.as_deref(), Some(cmap[&fx.asset_id].as_str()));
        let c_batch_reused: Option<String> = conn
            .query_row(
                "SELECT reused_from_batch_id FROM search_batches WHERE id = ?1",
                [&cmap[&fx.batch2]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(c_batch_reused.as_deref(), Some(cmap[&fx.batch1].as_str()));

        let c_nodes_json: String = conn
            .query_row(
                "SELECT nodes_json FROM project_boards WHERE project_id = ?1",
                [&cpid],
                |r| r.get(0),
            )
            .unwrap();
        let c_nodes: Value = serde_json::from_str(&c_nodes_json).unwrap();
        assert_eq!(c_nodes[0]["refId"], new_art.as_str());

        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&fresh_dir);
    }

    fn seed_simple_blob_project(conn: &Connection, dir: &Path) -> (String, String, String, Vec<u8>, String, Vec<u8>) {
        let pid = repo::new_id();
        let cid = repo::new_id();
        let aid = repo::new_id();
        let vid = repo::new_id();
        let mid = repo::new_id();
        let snap = repo::new_id();
        let asset_id = repo::new_id();
        let asset_bytes = b"blob validation asset".to_vec();
        let asset_sha = sha_hex(&asset_bytes);
        let asset_rel = format!(
            "attachments/objects/{}/{}/{}.bin",
            &asset_sha[0..2],
            &asset_sha[2..4],
            asset_sha
        );
        std::fs::create_dir_all(dir.join(&asset_rel).parent().unwrap()).unwrap();
        std::fs::write(dir.join(&asset_rel), &asset_bytes).unwrap();
        let disk_bytes = b"blob validation artifact".to_vec();
        let disk_rel = format!("artifacts/{aid}/{vid}.content");
        std::fs::create_dir_all(dir.join(format!("artifacts/{aid}"))).unwrap();
        std::fs::write(dir.join(&disk_rel), &disk_bytes).unwrap();
        let disk_sha = sha_hex(&disk_bytes);

        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES (?1, 'Blob项目', '', 'folder', 0, 1, 1)",
            [&pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, created_at, updated_at)
             VALUES (?1, '会话', ?2, 1, 1)",
            params![&cid, &pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
             VALUES (?1, ?2, 'user', '问题', 'done', 1)",
            params![&mid, &cid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', '大作品', ?3, 1, 1)",
            params![&aid, &cid, &vid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, language, content, file_path, sha256, created_at)
             VALUES (?1, ?2, NULL, 'user', NULL, NULL, ?3, ?4, 1)",
            params![&vid, &aid, &disk_rel, &disk_sha],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assets
             (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, confirmed, created_at, updated_at)
             VALUES (?1, ?2, 'a.bin', 'image', 'image/png', ?3, ?4, 'parsed', 1, 1, 1)",
            params![&asset_id, &asset_sha, asset_bytes.len() as i64, &asset_rel],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
             VALUES (?1, ?2, 'A', 0, 1)",
            params![&pid, &asset_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots
             (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, asset_id,
              asset_sha256, asset_name, created_at)
             VALUES (?1, 'manual', '来源', 1, '摘录', 'manualEntry', 1, ?2, ?3, 'a.bin', 1)",
            params![&snap, &asset_id, &asset_sha],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, created_at)
             VALUES (?1, ?2, ?3, '1', 'manual', 1)",
            params![repo::new_id(), &mid, &snap],
        )
        .unwrap();
        (pid, aid, vid, disk_bytes, asset_sha, asset_bytes)
    }

    #[test]
    fn rejects_missing_or_tampered_blobs_with_zero_db_and_disk_writes() {
        let conn = crate::repo::test_conn();
        let src_dir = temp_dir("blob-src");
        let (pid, _aid, _vid, _disk_bytes, asset_sha, _asset_bytes) =
            seed_simple_blob_project(&conn, &src_dir);
        let zip = src_dir.join("blob.museproject.zip");
        let manifest =
            export_project_transfer_with_data_dir(&conn, &src_dir, &pid, zip.to_str().unwrap(), true)
                .unwrap();
        let artifact_blob = manifest
            .checksums
            .keys()
            .find(|k| k.starts_with("blobs/artifact-"))
            .cloned()
            .unwrap();
        let asset_blob = manifest
            .checksums
            .keys()
            .find(|k| k.starts_with("blobs/asset-"))
            .cloned()
            .unwrap();
        let entries = read_zip_entries(&zip);
        assert!(entries.contains_key(&artifact_blob));
        assert!(entries.contains_key(&asset_blob));

        let assert_zero_writes = |label: &str, bad_zip: &Path| {
            let fresh = crate::repo::test_conn();
            let target = std::env::temp_dir().join(format!("mc-xfer-zero-{}", repo::new_id()));
            let before = table_counts(&fresh);
            let err = import_project_transfer_with_data_dir(&fresh, &target, bad_zip).unwrap_err();
            assert!(
                err.message.contains("校验") || err.message.contains("缺少") || err.message.contains("损坏"),
                "{label}: unexpected error: {}",
                err.message
            );
            assert_eq!(table_counts(&fresh), before, "{label}: DB must have zero writes");
            assert!(!target.exists(), "{label}: target data dir must have no disk writes");
        };

        // 1. Tampered artifact blob bytes without updating manifest checksum.
        let mut tampered = entries.clone();
        let mut bytes = tampered.get(&artifact_blob).unwrap().clone();
        bytes[0] ^= 0xff;
        tampered.insert(artifact_blob.clone(), bytes);
        let tampered_zip = src_dir.join("tampered.museproject.zip");
        write_zip_entries(&tampered_zip, &tampered);
        assert_zero_writes("tampered artifact blob", &tampered_zip);

        // 2. Blob removed from archive + manifest checksums while project.json still references it.
        let mut missing = entries.clone();
        let mut mf: ProjectTransferManifest =
            serde_json::from_slice(missing.get("manifest.json").unwrap()).unwrap();
        mf.checksums.remove(&artifact_blob);
        missing.remove(&artifact_blob);
        missing.insert("manifest.json".into(), serde_json::to_vec_pretty(&mf).unwrap());
        let missing_zip = src_dir.join("missing-artifact.museproject.zip");
        write_zip_entries(&missing_zip, &missing);
        assert_zero_writes("missing referenced artifact blob", &missing_zip);

        // 3. Asset blob removed from archive + manifest checksums while asset/source refs still point to it.
        let mut missing_asset = entries.clone();
        let mut mf: ProjectTransferManifest =
            serde_json::from_slice(missing_asset.get("manifest.json").unwrap()).unwrap();
        mf.checksums.remove(&asset_blob);
        missing_asset.remove(&asset_blob);
        missing_asset.insert("manifest.json".into(), serde_json::to_vec_pretty(&mf).unwrap());
        let missing_asset_zip = src_dir.join("missing-asset.museproject.zip");
        write_zip_entries(&missing_asset_zip, &missing_asset);
        assert_zero_writes("missing referenced asset blob", &missing_asset_zip);

        // 4. Manifest checksum entry exists but archive entry is missing.
        let mut absent = entries.clone();
        absent.remove(&asset_blob);
        let absent_zip = src_dir.join("absent-asset.museproject.zip");
        write_zip_entries(&absent_zip, &absent);
        assert_zero_writes("absent checksummed asset blob", &absent_zip);

        // 5. Valid bundle still imports into a fresh DB + dir and materializes both blobs.
        let fresh = crate::repo::test_conn();
        let fresh_dir = temp_dir("blob-fresh");
        let imp = import_project_transfer_with_data_dir(&fresh, &fresh_dir, &zip).unwrap();
        let asset_rel: String = fresh
            .query_row(
                "SELECT relative_path FROM assets WHERE sha256 = ?1",
                [&asset_sha],
                |r| r.get(0),
            )
            .unwrap();
        assert!(fresh_dir.join(&asset_rel).exists());
        let ver_path: String = fresh
            .query_row("SELECT file_path FROM artifact_versions LIMIT 1", [], |r| r.get(0))
            .unwrap();
        assert!(fresh_dir.join(&ver_path).exists());
        assert_eq!(imp.imported_project_id, pid);

        // 6. Missing source disk file makes export fail instead of silently dropping data.
        let moved = src_dir.join("moved-artifact.bin");
        std::fs::rename(src_dir.join(&ver_path_from_conn(&conn)), &moved).unwrap();
        let bad_export = src_dir.join("should-not-exist.zip");
        assert!(
            export_project_transfer_with_data_dir(
                &conn,
                &src_dir,
                &pid,
                bad_export.to_str().unwrap(),
                true
            )
            .is_err()
        );
        assert!(!bad_export.exists());
        std::fs::rename(&moved, src_dir.join(&ver_path_from_conn(&conn))).unwrap();

        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&fresh_dir);
    }

    fn ver_path_from_conn(conn: &Connection) -> String {
        conn.query_row("SELECT file_path FROM artifact_versions LIMIT 1", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn old_bundle_without_new_fields_deserializes_with_defaults() {
        let conn = crate::repo::test_conn();
        let dir = temp_dir("old-bundle");
        let pid = repo::new_id();
        let cid = repo::new_id();
        let mid = repo::new_id();
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES (?1, '旧版项目', '', 'folder', 0, 1, 1)",
            [&pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, created_at, updated_at)
             VALUES (?1, '旧会话', ?2, 1, 1)",
            params![&cid, &pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
             VALUES (?1, ?2, 'user', '旧消息', 'done', 1)",
            params![&mid, &cid],
        )
        .unwrap();

        let zip = dir.join("current.zip");
        export_project_transfer_with_data_dir(&conn, &dir, &pid, zip.to_str().unwrap(), true).unwrap();
        let mut entries = read_zip_entries(&zip);

        // Strip every newly added field to mimic an older schema_version=2 bundle.
        let mut project: Value = serde_json::from_slice(entries.get("project.json").unwrap()).unwrap();
        for key in [
            "currentInstructionRevisionId",
            "styleOverrideJson",
            "artifactEditProposals",
            "workflowRuns",
            "researchRuns",
            "searchBatches",
        ] {
            project.as_object_mut().unwrap().remove(key);
        }
        for msg in project["messages"].as_array_mut().unwrap() {
            let obj = msg.as_object_mut().unwrap();
            for key in [
                "blocksJson",
                "toolCallsJson",
                "reasoningContent",
                "usageJson",
                "error",
                "modelId",
                "sourcesJson",
                "projectInstructionRevisionId",
                "projectInstructionRevision",
                "editTargetJson",
            ] {
                obj.remove(key);
            }
        }
        for conv in project["conversations"].as_array_mut().unwrap() {
            let obj = conv.as_object_mut().unwrap();
            for key in [
                "archived",
                "archivedAt",
                "deletedAt",
                "originalProjectId",
                "systemPromptMode",
                "systemPromptOverride",
                "contextBudgetTokens",
                "preferredModelId",
                "toolApprovalPolicy",
                "webSearchEnabled",
            ] {
                obj.remove(key);
            }
        }
        let project_bytes = serde_json::to_vec_pretty(&project).unwrap();
        let mut manifest: ProjectTransferManifest =
            serde_json::from_slice(entries.get("manifest.json").unwrap()).unwrap();
        manifest
            .checksums
            .insert("project.json".into(), sha256_bytes(&project_bytes));
        entries.insert("project.json".into(), project_bytes);
        entries.insert("manifest.json".into(), serde_json::to_vec_pretty(&manifest).unwrap());
        let old_zip = dir.join("old.museproject.zip");
        write_zip_entries(&old_zip, &entries);

        let fresh = crate::repo::test_conn();
        let fresh_dir = temp_dir("old-bundle-fresh");
        let imp = import_project_transfer_with_data_dir(&fresh, &fresh_dir, &old_zip).unwrap();
        let content: String = fresh
            .query_row(
                "SELECT content FROM messages WHERE id = ?1",
                [&imp.id_map[&mid]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "旧消息");
        let (archived, deleted): (i64, Option<i64>) = fresh
            .query_row(
                "SELECT archived, deleted_at FROM conversations WHERE id = ?1",
                [&imp.id_map[&cid]],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(archived, 0);
        assert_eq!(deleted, None);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fresh_dir);
    }

    #[test]
    fn collision_import_remaps_ids_inside_json_columns() {
        let conn = crate::repo::test_conn();
        let src_dir = temp_dir("json-refs-src");

        let pid = repo::new_id();
        let cid = repo::new_id();
        let mid = repo::new_id();
        let aid = repo::new_id();
        let vid = repo::new_id();
        let sid = repo::new_id();
        let proposal = repo::new_id();

        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES (?1, 'JSON引用项目', '', 'folder', 0, 1, 1)",
            [&pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, created_at, updated_at)
             VALUES (?1, '会话', ?2, 1, 1)",
            params![&cid, &pid],
        )
        .unwrap();

        let tool_calls_json = serde_json::to_string(&serde_json::json!([{
            "callId": "call-1",
            "toolName": "artifact.create",
            "status": "completed",
            "summary": format!("见 {aid} 的创建结果"),
            "artifactId": aid,
            "artifactVersionId": vid,
            "artifactTitle": "作品标题",
        }]))
        .unwrap();
        let sources_json = serde_json::to_string(&serde_json::json!([{
            "id": "S1",
            "title": "来源A",
            "url": format!("https://example.com/ref/{aid}"),
            "snippet": "摘录",
            "retrievedAt": 10,
            "providerId": "prov",
            "providerName": "Provider",
            "query": "q",
            "sourceId": sid,
            "artifactId": aid,
            "conversationRef": format!("conversation:{cid}"),
        }]))
        .unwrap();
        let message_edit_target_json = serde_json::to_string(&serde_json::json!({
            "conversationId": cid,
            "artifactId": aid,
            "versionId": vid,
            "artifactTitle": "作品标题",
            "artifactType": "markdown",
            "target": {"kind": "markdownParagraph", "paragraphIndex": 0},
            "originalHash": "hash-1",
            "originalFragment": "原始片段",
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO messages
             (id, conversation_id, role, content, status, created_at, tool_calls, sources, edit_target_json)
             VALUES (?1, ?2, 'assistant', '回复', 'done', 2, ?3, ?4, ?5)",
            params![
                &mid,
                &cid,
                &tool_calls_json,
                &sources_json,
                &message_edit_target_json
            ],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', '作品', NULL, 3, 3)",
            params![&aid, &cid],
        )
        .unwrap();
        let version_edit_target_json = serde_json::to_string(&serde_json::json!({
            "kind": "compositionNode",
            "nodeId": aid,
            "artifactId": aid,
            "versionId": vid,
            "previewText": "预览文本",
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, content, created_at, edit_target_json)
             VALUES (?1, ?2, NULL, 'user', '# v1', 4, ?3)",
            params![&vid, &aid, &version_edit_target_json],
        )
        .unwrap();
        conn.execute(
            "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
            params![&vid, &aid],
        )
        .unwrap();

        let proposal_target_json = serde_json::to_string(&serde_json::json!({
            "kind": "markdownParagraph",
            "artifactId": aid,
            "versionId": vid,
            "previewText": "片段",
        }))
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_edit_proposals
             (id, conversation_id, artifact_id, base_version_id, target_json, original_hash,
              original_fragment, proposed_fragment, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'hash-1', '旧', '新', 'pending', 5)",
            params![&proposal, &cid, &aid, &vid, &proposal_target_json],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO source_snapshots
             (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'manual', '来源', 6, '摘录', 'manualEntry', 1, 6)",
            [&sid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, created_at)
             VALUES (?1, ?2, ?3, '1', 'manual', 6)",
            params![repo::new_id(), &mid, &sid],
        )
        .unwrap();

        let zip = src_dir.join("json-refs.museproject.zip");
        export_project_transfer_with_data_dir(&conn, &src_dir, &pid, zip.to_str().unwrap(), true)
            .unwrap();

        let collision = import_project_transfer_with_data_dir(&conn, &src_dir, &zip).unwrap();
        assert!(collision.remapped_for_collision);
        let map = &collision.id_map;
        let new_cid = map[&cid].clone();
        let new_mid = map[&mid].clone();
        let new_aid = map[&aid].clone();
        let new_vid = map[&vid].clone();
        let new_sid = map[&sid].clone();
        let new_proposal = map[&proposal].clone();
        assert_ne!(new_cid, cid);
        assert_ne!(new_mid, mid);
        assert_ne!(new_aid, aid);
        assert_ne!(new_vid, vid);
        assert_ne!(new_sid, sid);
        assert_ne!(new_proposal, proposal);

        let (c_tool_calls, c_sources, c_edit_target): (
            Option<String>,
            Option<String>,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT tool_calls, sources, edit_target_json FROM messages WHERE id = ?1",
                [&new_mid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();

        let tool_calls: Value =
            serde_json::from_str(c_tool_calls.as_deref().unwrap()).unwrap();
        assert_eq!(tool_calls[0]["artifactId"], new_aid.as_str());
        assert_eq!(tool_calls[0]["artifactVersionId"], new_vid.as_str());
        assert_eq!(tool_calls[0]["summary"], format!("见 {aid} 的创建结果"));
        assert_eq!(tool_calls[0]["artifactTitle"], "作品标题");
        assert_eq!(tool_calls[0]["toolName"], "artifact.create");

        let sources: Value = serde_json::from_str(c_sources.as_deref().unwrap()).unwrap();
        assert_eq!(sources[0]["sourceId"], new_sid.as_str());
        assert_eq!(sources[0]["artifactId"], new_aid.as_str());
        assert_eq!(
            sources[0]["conversationRef"],
            format!("conversation:{new_cid}")
        );
        assert_eq!(
            sources[0]["url"],
            format!("https://example.com/ref/{aid}")
        );
        assert_eq!(sources[0]["title"], "来源A");

        let edit_target: Value =
            serde_json::from_str(c_edit_target.as_deref().unwrap()).unwrap();
        assert_eq!(edit_target["conversationId"], new_cid.as_str());
        assert_eq!(edit_target["artifactId"], new_aid.as_str());
        assert_eq!(edit_target["versionId"], new_vid.as_str());
        assert_eq!(edit_target["artifactTitle"], "作品标题");
        assert_eq!(edit_target["originalFragment"], "原始片段");

        let c_version_edit_target: Option<String> = conn
            .query_row(
                "SELECT edit_target_json FROM artifact_versions WHERE id = ?1",
                [&new_vid],
                |r| r.get(0),
            )
            .unwrap();
        let version_edit_target: Value =
            serde_json::from_str(c_version_edit_target.as_deref().unwrap()).unwrap();
        assert_eq!(version_edit_target["nodeId"], new_aid.as_str());
        assert_eq!(version_edit_target["artifactId"], new_aid.as_str());
        assert_eq!(version_edit_target["versionId"], new_vid.as_str());
        assert_eq!(version_edit_target["kind"], "compositionNode");

        let c_proposal_target: String = conn
            .query_row(
                "SELECT target_json FROM artifact_edit_proposals WHERE id = ?1",
                [&new_proposal],
                |r| r.get(0),
            )
            .unwrap();
        let proposal_target: Value = serde_json::from_str(&c_proposal_target).unwrap();
        assert_eq!(proposal_target["artifactId"], new_aid.as_str());
        assert_eq!(proposal_target["versionId"], new_vid.as_str());
        assert_eq!(proposal_target["previewText"], "片段");

        let _ = std::fs::remove_dir_all(&src_dir);
    }

    #[test]
    fn rejects_bundles_with_missing_blob_refs_before_db_writes() {
        let conn = crate::repo::test_conn();
        let src_dir = temp_dir("missing-blob-ref-src");
        let pid = repo::new_id();
        let cid = repo::new_id();
        let aid = repo::new_id();
        let vid = repo::new_id();
        let asset_id = repo::new_id();
        let asset_bytes = b"project asset bytes".to_vec();
        let asset_sha = sha_hex(&asset_bytes);
        let asset_rel = format!(
            "attachments/objects/{}/{}/{}.bin",
            &asset_sha[0..2],
            &asset_sha[2..4],
            asset_sha
        );
        std::fs::create_dir_all(src_dir.join(&asset_rel).parent().unwrap()).unwrap();
        std::fs::write(src_dir.join(&asset_rel), &asset_bytes).unwrap();
        let disk_bytes = b"disk artifact bytes".to_vec();
        let disk_rel = format!("artifacts/{aid}/{vid}.content");
        std::fs::create_dir_all(src_dir.join(format!("artifacts/{aid}"))).unwrap();
        std::fs::write(src_dir.join(&disk_rel), &disk_bytes).unwrap();
        let disk_sha = sha_hex(&disk_bytes);

        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES (?1, '缺失blob引用项目', '', 'folder', 0, 1, 1)",
            [&pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, created_at, updated_at)
             VALUES (?1, '会话', ?2, 1, 1)",
            params![&cid, &pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', '作品', NULL, 1, 1)",
            params![&aid, &cid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions
             (id, artifact_id, parent_id, source, language, content, file_path, sha256, created_at)
             VALUES (?1, ?2, NULL, 'user', NULL, NULL, ?3, ?4, 1)",
            params![&vid, &aid, &disk_rel, &disk_sha],
        )
        .unwrap();
        conn.execute(
            "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
            params![&vid, &aid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assets
             (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, confirmed, created_at, updated_at)
             VALUES (?1, ?2, 'a.bin', 'image', 'image/png', ?3, ?4, 'parsed', 1, 1, 1)",
            params![
                &asset_id,
                &asset_sha,
                asset_bytes.len() as i64,
                &asset_rel
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
             VALUES (?1, ?2, 'A', 0, 1)",
            params![&pid, &asset_id],
        )
        .unwrap();

        let zip = src_dir.join("blob-refs.museproject.zip");
        export_project_transfer_with_data_dir(&conn, &src_dir, &pid, zip.to_str().unwrap(), true)
            .unwrap();
        let entries = read_zip_entries(&zip);
        let original_project: Value =
            serde_json::from_slice(entries.get("project.json").unwrap()).unwrap();

        let assert_zero_writes = |label: &str, bad_zip: &Path| {
            let fresh = crate::repo::test_conn();
            let target =
                std::env::temp_dir().join(format!("mc-xfer-missing-ref-{}", repo::new_id()));
            let before = table_counts(&fresh);
            let err = import_project_transfer_with_data_dir(&fresh, &target, bad_zip).unwrap_err();
            assert!(
                err.message.contains("校验")
                    || err.message.contains("缺少")
                    || err.message.contains("损坏")
                    || err.message.contains("二进制"),
                "{label}: unexpected error: {}",
                err.message
            );
            assert_eq!(table_counts(&fresh), before, "{label}: DB must have zero writes");
            assert!(!target.exists(), "{label}: target data dir must have no disk writes");
        };

        // 1. Asset with blob_key omitted/null must be rejected even when no source snapshot references it.
        let mut missing_asset_key = original_project.clone();
        missing_asset_key["assets"][0]["blobKey"] = Value::Null;
        let missing_asset_key_zip = src_dir.join("missing-asset-key.museproject.zip");
        write_zip_with_project_json(&missing_asset_key_zip, &entries, &missing_asset_key);
        assert_zero_writes("asset without blobKey", &missing_asset_key_zip);

        // 2. Asset blob_key points at a blob absent from the archive.
        let mut missing_asset_blob = original_project.clone();
        missing_asset_blob["assets"][0]["blobKey"] =
            Value::String("blobs/asset-does-not-exist.bin".into());
        let missing_asset_blob_zip = src_dir.join("missing-asset-blob.museproject.zip");
        write_zip_with_project_json(&missing_asset_blob_zip, &entries, &missing_asset_blob);
        assert_zero_writes("asset blob absent", &missing_asset_blob_zip);

        // 3. Artifact version with neither inline content nor disk_blob_key.
        let mut missing_version_blob = original_project.clone();
        missing_version_blob["artifactVersions"][0]["content"] = Value::Null;
        missing_version_blob["artifactVersions"][0]["diskBlobKey"] = Value::Null;
        let missing_version_blob_zip = src_dir.join("missing-version-blob.museproject.zip");
        write_zip_with_project_json(&missing_version_blob_zip, &entries, &missing_version_blob);
        assert_zero_writes(
            "version without content or diskBlobKey",
            &missing_version_blob_zip,
        );

        let _ = std::fs::remove_dir_all(&src_dir);
    }

    #[test]
    fn brand_only_asset_roundtrips_through_collision_import() {
        let src_conn = crate::repo::test_conn();
        let src_dir = temp_dir("brand-only-src");
        let pid = repo::new_id();
        let asset_id = repo::new_id();
        let asset_bytes = b"brand-only logo bytes".to_vec();
        let asset_sha = sha_hex(&asset_bytes);
        let asset_rel = format!(
            "attachments/objects/{}/{}/{}.bin",
            &asset_sha[0..2],
            &asset_sha[2..4],
            asset_sha
        );
        std::fs::create_dir_all(src_dir.join(&asset_rel).parent().unwrap()).unwrap();
        std::fs::write(src_dir.join(&asset_rel), &asset_bytes).unwrap();

        src_conn
            .execute(
                "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
                 VALUES (?1, '品牌资源项目', '', 'folder', 0, 1, 1)",
                [&pid],
            )
            .unwrap();
        src_conn
            .execute(
                "INSERT INTO assets
                 (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, confirmed, created_at, updated_at)
                 VALUES (?1, ?2, 'brand-logo.png', 'image', 'image/png', ?3, ?4, 'parsed', 1, 2, 2)",
                params![
                    &asset_id,
                    &asset_sha,
                    asset_bytes.len() as i64,
                    &asset_rel
                ],
            )
            .unwrap();
        // Only project_brands references this asset (no project_assets/message_assets/mentions/snapshots).
        src_conn
            .execute(
                "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
                 VALUES (?1, '{\"primary\":\"#abcdef\"}', '[\"Inter\"]', ?2, 3)",
                params![
                    &pid,
                    serde_json::to_string(&vec![&asset_id]).unwrap()
                ],
            )
            .unwrap();

        let zip = src_dir.join("brand-only.museproject.zip");
        let manifest =
            export_project_transfer_with_data_dir(&src_conn, &src_dir, &pid, zip.to_str().unwrap(), true)
                .unwrap();
        let asset_blob = format!("blobs/asset-{asset_sha}.bin");
        assert!(
            manifest.checksums.contains_key(&asset_blob),
            "brand-only asset blob must be exported"
        );
        assert_eq!(manifest.counts.get("assets"), Some(&1));
        let entries = read_zip_entries(&zip);
        let bundle_json: Value =
            serde_json::from_slice(entries.get("project.json").unwrap()).unwrap();
        assert_eq!(bundle_json["assets"].as_array().unwrap().len(), 1);
        assert_eq!(bundle_json["assets"][0]["id"], asset_id.as_str());

        // Collision target DB already has a project with the same ID but no asset row, so the
        // imported asset receives a freshly remapped ID.
        let dst_conn = crate::repo::test_conn();
        dst_conn
            .execute(
                "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
                 VALUES (?1, '已有项目', '', 'folder', 0, 1, 1)",
                [&pid],
            )
            .unwrap();
        let dst_dir = std::env::temp_dir().join(format!("mc-xfer-brand-dst-{}", repo::new_id()));
        let imp = import_project_transfer_with_data_dir(&dst_conn, &dst_dir, &zip).unwrap();
        assert!(imp.remapped_for_collision);
        assert_ne!(imp.imported_project_id, pid);
        let new_asset_id = imp.id_map[&asset_id].clone();
        assert_ne!(new_asset_id, asset_id);

        let brand_asset_ids_json: String = dst_conn
            .query_row(
                "SELECT asset_ids_json FROM project_brands WHERE project_id = ?1",
                [&imp.imported_project_id],
                |r| r.get(0),
            )
            .unwrap();
        let brand_asset_ids: Vec<String> = serde_json::from_str(&brand_asset_ids_json).unwrap();
        assert_eq!(brand_asset_ids, vec![new_asset_id.clone()]);

        let (sha, rel): (String, String) = dst_conn
            .query_row(
                "SELECT sha256, relative_path FROM assets WHERE id = ?1",
                [&new_asset_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(sha, asset_sha);
        assert_eq!(std::fs::read(dst_dir.join(&rel)).unwrap(), asset_bytes);

        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&dst_dir);
    }
}
