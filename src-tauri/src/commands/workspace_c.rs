//! Commands for C01-C04: Composition visual patches, node geometry/lock/cycle-guarded ops,
//! region annotations & transactional batch proposal decisions, and isolated HTML/SVG source edits.

use super::conversation::lock_db;
use crate::contract::{
    AnnotationRegion, AppError, AppResult, ArtifactDocument, ArtifactEditProposalCreateInput,
    ArtifactEditTarget, ArtifactProposalBatchDecisionInput, ArtifactProposalBatchDecisionResult,
    ArtifactRegionAnnotation, ArtifactTargetKind, ArtifactType, CompositionVisualPatch,
    IsolatedNodeSelection, IsolatedVisualEditInput, VisualNodeOperation,
};
use crate::repo;
use crate::AppState;
use rusqlite::{params, OptionalExtension};
use tauri::State;

#[tauri::command]
pub fn artifact_apply_visual_patch(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    patch: CompositionVisualPatch,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        Some(&base_version_id),
    )?;
    if doc.r#type != ArtifactType::Composition {
        return Err(AppError::invalid("可视化选区补丁仅适用于 Composition 作品"));
    }
    let next_content = crate::artifact_spec::apply_visual_patch(&doc.content, &patch)?;
    let updated = repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &next_content,
        None,
        "user",
        Some("可视化选区编辑"),
        None,
        None,
        None,
        None,
        None,
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &updated.id);
    Ok(updated)
}

#[tauri::command]
pub fn artifact_apply_node_ops(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    operations: Vec<VisualNodeOperation>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        Some(&base_version_id),
    )?;
    if doc.r#type != ArtifactType::Composition {
        return Err(AppError::invalid("节点几何操作仅适用于 Composition 作品"));
    }
    let next_content = repo::component_chat::apply_visual_node_ops(&doc.content, &operations)?;
    let updated = repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &next_content,
        None,
        "user",
        Some("画布节点布局调整"),
        None,
        None,
        None,
        None,
        None,
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &updated.id);
    Ok(updated)
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionAnnotationDraft {
    pub region: AnnotationRegion,
    pub note: String,
    #[serde(default)]
    pub proposed_fragment: Option<String>,
}

#[tauri::command]
pub fn artifact_region_annotations_batch(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    items: Vec<RegionAnnotationDraft>,
) -> AppResult<Vec<ArtifactRegionAnnotation>> {
    if items.is_empty() {
        return Err(AppError::invalid("批注列表不能为空"));
    }
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        None,
    )?;
    if doc.version_id != base_version_id {
        return Err(AppError::invalid("作品版本已更新，当前基版批注已过期，请刷新后重试"));
    }

    let now = repo::now_ms();
    let mut created = Vec::with_capacity(items.len());
    for item in items {
        let note = item.note.trim();
        if note.is_empty() {
            return Err(AppError::invalid("区域批注说明不能为空"));
        }
        let ann_id = repo::new_id();
        let proposal_id = if let Some(proposed) = item.proposed_fragment.as_deref() {
            let prop = repo::artifact::proposal_create(
                &conn,
                &state.data_dir,
                &ArtifactEditProposalCreateInput {
                    conversation_id: conversation_id.clone(),
                    artifact_id: artifact_id.clone(),
                    base_version_id: base_version_id.clone(),
                    target: ArtifactEditTarget {
                        kind: ArtifactTargetKind::WholeDocument,
                        node_id: None,
                        start_line: None,
                        end_line: None,
                        paragraph_index: None,
                        occurrence: None,
                        heading_path: Vec::new(),
                        preview_text: item.region.label.clone(),
                    },
                    proposed_fragment: proposed.to_owned(),
                    proposed_title: None,
                    change_summary: Some(note.to_owned()),
                    request_id: None,
                    call_id: None,
                },
            )?;
            Some(prop.id)
        } else {
            None
        };
        conn.execute(
            "INSERT INTO artifact_region_annotations
             (id, conversation_id, artifact_id, base_version_id, region_json, note, proposal_id, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', ?8)",
            params![
                ann_id,
                conversation_id,
                artifact_id,
                base_version_id,
                serde_json::to_string(&item.region)?,
                note,
                proposal_id,
                now,
            ],
        )?;
        created.push(ArtifactRegionAnnotation {
            id: ann_id,
            artifact_id: artifact_id.clone(),
            base_version_id: base_version_id.clone(),
            region: item.region,
            note: note.to_owned(),
            proposal_id,
            status: "open".into(),
        });
    }
    Ok(created)
}

pub(crate) fn artifact_proposal_resolve_batch_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    input: &ArtifactProposalBatchDecisionInput,
) -> AppResult<ArtifactProposalBatchDecisionResult> {
    let tx = conn.unchecked_transaction()?;
    let current = repo::artifact::read_scoped(
        &tx,
        data_dir,
        &input.conversation_id,
        &input.artifact_id,
        None,
    )?;
    if current.version_id != input.base_version_id {
        return Err(AppError::invalid(
            "作品已被另一窗口或新操作修改，已拒绝过期的批量提案提交，请刷新后重审",
        ));
    }
    let mut accepted_ids = Vec::new();
    let mut rejected_ids = Vec::new();
    let mut kept_ids = Vec::new();
    let mut working_content = current.content.clone();
    let mut working_version_id = current.version_id.clone();
    let mut applied_version_id = None;

    for entry in &input.decisions {
        if !input.proposal_ids.contains(&entry.proposal_id) {
            return Err(AppError::invalid(format!(
                "提案 {} 不在本次批处理列表中",
                entry.proposal_id
            )));
        }
        match entry.decision.trim().to_ascii_lowercase().as_str() {
            "accept" => {
                // Apply proposal atomically inside the shared transaction, chaining onto the latest
                // content/version when multiple proposals are accepted in one batch (C03 / Q02-10).
                let row: Option<(String, String, Option<String>)> = tx
                    .query_row(
                        "SELECT status, proposed_content, summary FROM artifact_edit_proposals
                         WHERE id = ?1 AND artifact_id = ?2 AND conversation_id = ?3",
                        params![entry.proposal_id, input.artifact_id, input.conversation_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let (status, proposed_content, summary) =
                    row.ok_or_else(|| AppError::not_found(format!("提案 {} 不存在", entry.proposal_id)))?;
                if status != "pending" {
                    return Err(AppError::invalid(format!("提案 {} 非待处理状态，无法接受", entry.proposal_id)));
                }
                let next_content = if proposed_content.trim().is_empty() {
                    working_content.clone()
                } else {
                    proposed_content
                };
                let doc = repo::artifact::update_with_options(
                    &tx,
                    data_dir,
                    &input.artifact_id,
                    &working_version_id,
                    &next_content,
                    None,
                    "user",
                    summary.as_deref().or(Some("批量接受修改提案")),
                    None,
                    None,
                    None,
                    None,
                    None,
                )?;
                tx.execute(
                    "UPDATE artifact_edit_proposals SET status = 'applied', applied_version_id = ?1, resolved_at = ?2 WHERE id = ?3",
                    params![doc.version_id, repo::now_ms(), entry.proposal_id],
                )?;
                working_content = doc.content;
                working_version_id = doc.version_id.clone();
                applied_version_id = Some(doc.version_id);
                accepted_ids.push(entry.proposal_id.clone());
            }
            "reject" => {
                let affected = tx.execute(
                    "UPDATE artifact_edit_proposals SET status = 'rejected', resolved_at = ?1
                     WHERE id = ?2 AND conversation_id = ?3 AND status = 'pending'",
                    params![repo::now_ms(), entry.proposal_id, input.conversation_id],
                )?;
                if affected == 0 {
                    return Err(AppError::invalid(format!("提案 {} 不存在或已被处理", entry.proposal_id)));
                }
                rejected_ids.push(entry.proposal_id.clone());
            }
            "keep" => {
                kept_ids.push(entry.proposal_id.clone());
            }
            other => {
                return Err(AppError::invalid(format!("不支持的提案决策：{other}")));
            }
        }
    }

    tx.commit()?;
    Ok(ArtifactProposalBatchDecisionResult {
        applied_version_id,
        accepted_ids,
        rejected_ids,
        kept_ids,
    })
}

#[tauri::command]
pub fn artifact_proposal_resolve_batch(
    state: State<'_, AppState>,
    input: ArtifactProposalBatchDecisionInput,
) -> AppResult<ArtifactProposalBatchDecisionResult> {
    let conn = lock_db(&state)?;
    artifact_proposal_resolve_batch_inner(&conn, &state.data_dir, &input)
}

#[tauri::command]
pub fn artifact_isolated_inspect_tree(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: Option<String>,
) -> AppResult<Vec<IsolatedNodeSelection>> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        version_id.as_deref(),
    )?;
    let is_svg = match doc.r#type {
        ArtifactType::Html => false,
        ArtifactType::Svg => true,
        _ => return Err(AppError::invalid("仅支持对 HTML 或 SVG 作品解析隔离源码树")),
    };
    Ok(crate::artifact_preview::inspect_isolated_source_tree(
        &doc.content,
        is_svg,
    ))
}

#[tauri::command]
pub fn artifact_isolated_issue_nonce(_state: State<'_, AppState>) -> AppResult<String> {
    Ok(crate::artifact_preview::issue_overlay_nonce())
}

#[tauri::command]
pub fn artifact_isolated_apply_edits(
    state: State<'_, AppState>,
    input: IsolatedVisualEditInput,
) -> AppResult<ArtifactDocument> {
    if !crate::artifact_preview::verify_overlay_message_nonce(&input.nonce) {
        return Err(AppError::invalid("缺少、伪造或已失效的覆盖层消息 nonce，已拒绝编辑"));
    }
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &input.conversation_id,
        &input.artifact_id,
        Some(&input.base_version_id),
    )?;
    let is_svg = match doc.r#type {
        ArtifactType::Html => false,
        ArtifactType::Svg => true,
        _ => return Err(AppError::invalid("仅支持对 HTML 或 SVG 作品执行隔离源码编辑")),
    };
    let updated_source = crate::artifact_preview::apply_isolated_source_edits(
        &doc.content,
        is_svg,
        &input.source_range,
        &input.node_fingerprint,
        &input.operations,
    )?;
    let updated = repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &input.artifact_id,
        &input.base_version_id,
        &updated_source,
        None,
        "user",
        Some("隔离可视化编辑"),
        None,
        None,
        None,
        None,
        None,
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &updated.id);
    Ok(updated)
}
