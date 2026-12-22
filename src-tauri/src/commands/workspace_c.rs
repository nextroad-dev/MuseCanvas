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
use serde_json::Value;
use base64::Engine as _;
use rusqlite::{params, OptionalExtension};
use tauri::State;

fn resolve_visual_patch_assets(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    asset_id: &str,
) -> AppResult<(Option<String>, Option<String>)> {
    crate::repo::asset::validate_conversation_asset_access(conn, conversation_id, asset_id)?;
    let (record, rel_path) = crate::repo::asset::get_with_path(conn, asset_id)?;
    if !record.confirmed {
        return Err(AppError::invalid("图片资源尚未确认授权，无法用于可视化编辑"));
    }
    let bytes =
        crate::attachments::store::read_object_bytes(data_dir, &rel_path, &record.sha256)?;
    if bytes.len() > 300 * 1024 {
        return Err(AppError::invalid(
            "图片资源体积过大，无法嵌入 Composition 作品（上限 300 KiB）",
        ));
    }
    let mime = record.mime.trim().to_ascii_lowercase();
    match mime.as_str() {
        "image/svg+xml" => {
            let svg = String::from_utf8(bytes)
                .map_err(|_| AppError::invalid("SVG 图片资源不是有效 UTF-8"))?;
            let lower = svg.to_ascii_lowercase();
            if lower.contains("<script") || lower.contains("javascript:") {
                return Err(AppError::invalid("SVG 图片资源包含可执行脚本，已拒绝嵌入"));
            }
            let data_url = format!(
                "data:image/svg+xml;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(svg.as_bytes())
            );
            Ok((Some(svg), Some(data_url)))
        }
        "image/png" | "image/jpeg" | "image/jpg" | "image/webp" => {
            let data_url = format!(
                "data:{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&bytes)
            );
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 450" width="800" height="450"><image href="{data_url}" width="800" height="450"/></svg>"#
            );
            Ok((Some(svg), Some(data_url)))
        }
        _ => Err(AppError::invalid(
            "仅支持 PNG / JPEG / WebP / SVG 图片资源用于可视化编辑",
        )),
    }
}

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
    let (asset_svg, asset_data_url) = match patch.asset_id.as_deref() {
        Some(asset_id) => {
            let (svg, data_url) =
                resolve_visual_patch_assets(&conn, &state.data_dir, &conversation_id, asset_id)?;
            (svg, data_url)
        }
        None => (None, None),
    };
    let next_content = crate::artifact_spec::apply_visual_patch_with_assets(
        &doc.content,
        &patch,
        asset_svg.as_deref(),
        asset_data_url.as_deref(),
    )?;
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

pub fn artifact_region_annotations_batch_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    artifact_id: &str,
    base_version_id: &str,
    items: Vec<RegionAnnotationDraft>,
) -> AppResult<Vec<ArtifactRegionAnnotation>> {
    if items.is_empty() {
        return Err(AppError::invalid("批注列表不能为空"));
    }
    let tx = conn.unchecked_transaction()?;
    let doc = repo::artifact::read_scoped(&tx, data_dir, conversation_id, artifact_id, None)?;
    if doc.version_id != base_version_id {
        return Err(AppError::invalid(
            "作品版本已更新，当前基版批注已过期，请刷新后重试",
        ));
    }

    let now = repo::now_ms();
    let mut created = Vec::with_capacity(items.len());
    for item in items {
        let note = item.note.trim();
        if note.is_empty() {
            return Err(AppError::invalid("区域批注说明不能为空"));
        }
        let region = &item.region;
        if !region.x.is_finite()
            || !region.y.is_finite()
            || !region.width.is_finite()
            || !region.height.is_finite()
            || region.width <= 0.0
            || region.height <= 0.0
            || region.x.abs() > 1_000_000.0
            || region.y.abs() > 1_000_000.0
            || region.width > 1_000_000.0
            || region.height > 1_000_000.0
        {
            return Err(AppError::invalid("区域批注坐标或宽高不合法"));
        }
        let ann_id = repo::new_id();
        // Bind every region annotation to a real local target (never a whole-document replacement).
        // Markdown/HTML uses the annotated paragraph line; Composition binds to the first matching node.
        let target: ArtifactEditTarget = if doc.r#type == ArtifactType::Composition {
            let parsed: Value = serde_json::from_str(&doc.content)
                .map_err(|e| AppError::invalid(format!("Composition JSON 无效：{e}")))?;
            let rendered = if parsed["schemaVersion"] == 2 {
                crate::artifact_spec::composer::rendered(&parsed)?
            } else {
                parsed.get("root").cloned().unwrap_or(Value::Null)
            };
            fn first_leaf_id(node: &Value, want: Option<&str>) -> Option<String> {
                if let Some(id) = node.get("id").and_then(Value::as_str) {
                    if node.get("type").and_then(Value::as_str) != Some("Page") {
                        let id_matches = want == Some(id);
                        let text_matches = want.is_some_and(|label| {
                            node.get("props")
                                .map(|p| p.to_string().contains(label))
                                .unwrap_or(false)
                                || node
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .is_some_and(|t| t.contains(label))
                        });
                        if id_matches || text_matches {
                            return Some(id.to_owned());
                        }
                    }
                }
                if let Some(children) = node.get("children").and_then(Value::as_array) {
                    for child in children {
                        if let Some(id) = first_leaf_id(child, want) {
                            return Some(id);
                        }
                    }
                }
                None
            }
            fn first_leaf_any(node: &Value) -> Option<String> {
                if let Some(id) = node.get("id").and_then(Value::as_str) {
                    if node.get("type").and_then(Value::as_str) != Some("Page")
                        && node
                            .get("children")
                            .and_then(Value::as_array)
                            .is_none_or(|arr| arr.is_empty())
                    {
                        return Some(id.to_owned());
                    }
                }
                if let Some(children) = node.get("children").and_then(Value::as_array) {
                    for child in children {
                        if let Some(id) = first_leaf_any(child) {
                            return Some(id);
                        }
                    }
                }
                None
            }
            let node_id = first_leaf_id(&rendered, item.region.label.as_deref())
                .or_else(|| first_leaf_any(&rendered))
                .or_else(|| {
                    rendered
                        .get("id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
                .ok_or_else(|| AppError::invalid("Composition 中未找到可批注的节点"))?;
            ArtifactEditTarget {
                kind: ArtifactTargetKind::CompositionNode,
                node_id: Some(node_id),
                start_line: None,
                end_line: None,
                paragraph_index: None,
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: item.region.label.clone(),
            }
        } else {
            let line_count = doc.content.lines().count().max(1) as u32;
            let line = ((item.region.y.max(0.0) as u32 / 24) + 1).clamp(1, line_count);
            ArtifactEditTarget {
                kind: ArtifactTargetKind::MarkdownParagraph,
                node_id: None,
                start_line: Some(line),
                end_line: Some(line),
                paragraph_index: None,
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: item.region.label.clone(),
            }
        };
        let spec = repo::artifact::target_to_patch_spec(&target)?;
        let located = repo::artifact::locate_target(doc.r#type, &doc.content, &spec, None)?;
        let requested = item
            .proposed_fragment
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let proposed_fragment = match requested {
            Some(fragment) => {
                if doc.r#type == ArtifactType::Composition {
                    let parsed_fragment: Value = serde_json::from_str(fragment).map_err(|_| {
                        AppError::invalid("Composition 区域批注建议片段必须是合法节点 JSON")
                    })?;
                    let node_id = target.node_id.as_deref().unwrap_or("");
                    if parsed_fragment.get("id").and_then(Value::as_str) != Some(node_id) {
                        return Err(AppError::invalid(
                            "Composition 批注建议片段必须保留目标节点 id",
                        ));
                    }
                }
                fragment.to_owned()
            }
            // No replacement fragment: preserve the annotation as a no-op suggestion proposal
            // so accept/reject/keep can each be decided without ever overwriting whole content.
            None => located.original_fragment.clone(),
        };
        let prop = repo::artifact::proposal_create(
            &tx,
            data_dir,
            &ArtifactEditProposalCreateInput {
                conversation_id: conversation_id.to_owned(),
                artifact_id: artifact_id.to_owned(),
                base_version_id: base_version_id.to_owned(),
                target,
                proposed_fragment,
                proposed_title: None,
                change_summary: Some(note.to_owned()),
                request_id: None,
                call_id: None,
            },
        )?;
        let proposal_id = Some(prop.id);
        tx.execute(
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
            artifact_id: artifact_id.to_owned(),
            base_version_id: base_version_id.to_owned(),
            region: item.region,
            note: note.to_owned(),
            proposal_id,
            status: "open".into(),
        });
    }
    tx.commit()?;
    Ok(created)
}

#[tauri::command]
pub fn artifact_region_annotations_batch(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    items: Vec<RegionAnnotationDraft>,
) -> AppResult<Vec<ArtifactRegionAnnotation>> {
    let conn = lock_db(&state)?;
    artifact_region_annotations_batch_inner(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &base_version_id,
        items,
    )
}

pub(crate) fn artifact_proposal_resolve_batch_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    input: &ArtifactProposalBatchDecisionInput,
) -> AppResult<ArtifactProposalBatchDecisionResult> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files: Vec<std::path::PathBuf> = Vec::new();
    let outcome = (|| -> AppResult<ArtifactProposalBatchDecisionResult> {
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
                    let row: Option<(String, String, String, String, Option<String>, String, String)> = tx
                        .query_row(
                            "SELECT status, base_version_id, target_json, original_hash, proposed_title, proposed_fragment, change_summary
                             FROM artifact_edit_proposals
                             WHERE id = ?1 AND artifact_id = ?2 AND conversation_id = ?3",
                            params![entry.proposal_id, input.artifact_id, input.conversation_id],
                            |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    r.get(2)?,
                                    r.get(3)?,
                                    r.get(4)?,
                                    r.get(5)?,
                                    r.get(6)?,
                                ))
                            },
                        )
                        .optional()?;
                    let (
                        status,
                        proposal_base_version_id,
                        target_json,
                        original_hash,
                        proposed_title,
                        proposed_fragment,
                        change_summary,
                    ) = row.ok_or_else(|| {
                        AppError::not_found(format!("提案 {} 不存在", entry.proposal_id))
                    })?;
                    if status != "pending" {
                        return Err(AppError::invalid(format!(
                            "提案 {} 非待处理状态，无法接受",
                            entry.proposal_id
                        )));
                    }
                    if proposal_base_version_id != input.base_version_id {
                        return Err(AppError::invalid(
                            "提案基于过期的基线版本，已拒绝并请刷新后重审",
                        ));
                    }
                    let target: crate::contract::ArtifactEditTarget =
                        serde_json::from_str(&target_json).map_err(|e| {
                            AppError::invalid(format!("提案目标描述无效：{e}"))
                        })?;
                    let spec = repo::artifact::target_to_patch_spec(&target)?;
                    let computed = repo::artifact::compute_targeted_patch(
                        current.r#type,
                        &working_content,
                        &spec,
                        &original_hash,
                        &proposed_fragment,
                    )?;
                    if computed.is_noop && proposed_title.is_none() {
                        tx.execute(
                            "UPDATE artifact_edit_proposals SET status = 'cancelled', result_version_id = NULL, resolved_at = ?1
                             WHERE id = ?2 AND status = 'pending'",
                            params![repo::now_ms(), entry.proposal_id],
                        )?;
                        accepted_ids.push(entry.proposal_id.clone());
                        continue;
                    }
                    let trimmed_summary = change_summary.trim();
                    let fallback_summary = if trimmed_summary.is_empty() {
                        Some("批量接受修改提案")
                    } else {
                        Some(trimmed_summary)
                    };
                    let doc = repo::artifact::update_with_options_in_tx(
                        &tx,
                        data_dir,
                        &input.artifact_id,
                        &working_version_id,
                        &computed.new_full_content,
                        proposed_title.as_deref(),
                        "user",
                        fallback_summary,
                        None,
                        None,
                        None,
                        None,
                        None,
                        &mut created_files,
                    )?;
                    let changed = tx.execute(
                        "UPDATE artifact_edit_proposals SET status = 'applied', result_version_id = ?1, resolved_at = ?2 WHERE id = ?3 AND status = 'pending'",
                        params![doc.version_id, repo::now_ms(), entry.proposal_id],
                    )?;
                    if changed != 1 {
                        return Err(AppError::invalid(format!(
                            "提案 {} 已被并发处理，批量提交已回滚",
                            entry.proposal_id
                        )));
                    }
                    // Preserve source bindings onto every accepted new version (not only Composition v2)
                    // and revalidate binding references against the new content.
                    let is_v2_comp = current.r#type == ArtifactType::Composition
                        && serde_json::from_str::<Value>(&doc.content)
                            .ok()
                            .and_then(|v| v.get("schemaVersion").and_then(|s| s.as_u64()))
                            == Some(2);
                    if !is_v2_comp {
                        crate::citations::binding::copy_bindings_to_version(
                            &tx,
                            &input.artifact_id,
                            &working_version_id,
                            &doc.version_id,
                            None,
                        )?;
                    }
                    crate::citations::binding::revalidate_version_bindings(
                        &tx,
                        &input.artifact_id,
                        &doc.version_id,
                        &doc.content,
                    )?;
                    working_content = doc.content;
                    working_version_id = doc.version_id.clone();
                    applied_version_id = Some(doc.version_id);
                    accepted_ids.push(entry.proposal_id.clone());
                }
                "reject" => {
                    let affected = tx.execute(
                        "UPDATE artifact_edit_proposals SET status = 'rejected', resolved_at = ?1
                         WHERE id = ?2 AND conversation_id = ?3 AND artifact_id = ?4 AND status = 'pending'",
                        params![repo::now_ms(), entry.proposal_id, input.conversation_id, input.artifact_id],
                    )?;
                    if affected == 0 {
                        return Err(AppError::invalid(format!(
                            "提案 {} 不存在或已被处理",
                            entry.proposal_id
                        )));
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

        Ok(ArtifactProposalBatchDecisionResult {
            applied_version_id,
            accepted_ids,
            rejected_ids,
            kept_ids,
        })
    })();
    match outcome {
        Ok(result) => {
            tx.commit()?;
            Ok(result)
        }
        Err(error) => {
            for path in &created_files {
                let _ = std::fs::remove_file(path);
            }
            Err(error)
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        ArtifactEditProposalCreateInput, ArtifactEditTarget, ArtifactTargetKind,
        ArtifactType, IsolatedEditOp, ProposalDecisionEntry,
    };
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("workspace-c-{name}-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn markdown_proposal(
        conv_id: &str,
        artifact_id: &str,
        version_id: &str,
        line: u32,
        replacement: &str,
    ) -> ArtifactEditProposalCreateInput {
        ArtifactEditProposalCreateInput {
            conversation_id: conv_id.to_owned(),
            artifact_id: artifact_id.to_owned(),
            base_version_id: version_id.to_owned(),
            target: ArtifactEditTarget {
                kind: ArtifactTargetKind::MarkdownParagraph,
                node_id: None,
                start_line: Some(line),
                end_line: Some(line),
                paragraph_index: None,
                occurrence: None,
                heading_path: Vec::new(),
                preview_text: None,
            },
            proposed_fragment: replacement.to_owned(),
            proposed_title: None,
            change_summary: Some(format!("改写第 {line} 行")),
            request_id: None,
            call_id: None,
        }
    }

    #[test]
    fn q02r2_03_c03_batch_accept_applies_multiple_proposals_atomically() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-batch-ok");
        let conv = repo::conversation::create(&conn, "C03").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "alpha\n\nbeta\n",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let p1 = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "alpha1"),
        )
        .unwrap();
        let p2 = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 3, "beta1"),
        )
        .unwrap();
        let input = ArtifactProposalBatchDecisionInput {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            base_version_id: doc.version_id.clone(),
            proposal_ids: vec![p1.id.clone(), p2.id.clone()],
            decisions: vec![
                ProposalDecisionEntry {
                    proposal_id: p1.id.clone(),
                    decision: "accept".into(),
                },
                ProposalDecisionEntry {
                    proposal_id: p2.id.clone(),
                    decision: "accept".into(),
                },
            ],
        };
        let result = artifact_proposal_resolve_batch_inner(&conn, &dir, &input).unwrap();
        assert_eq!(result.accepted_ids.len(), 2);
        assert!(result.applied_version_id.is_some());
        let latest = repo::artifact::read(&conn, &dir, &doc.id, None).unwrap();
        assert_eq!(latest.content, "alpha1\n\nbeta1\n");
        assert_eq!(repo::artifact::history(&conn, &doc.id).unwrap().len(), 3);
        let stored = repo::artifact::proposal_list(&conn, &conv.id, Some(&doc.id)).unwrap();
        assert!(stored.iter().all(|p| p.status == crate::contract::ArtifactProposalStatus::Applied));
        assert!(stored.iter().all(|p| p.result_version_id.is_some()));
        assert!(stored
            .iter()
            .any(|p| p.result_version_id.as_deref() == result.applied_version_id.as_deref()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r2_03_c03_batch_rolls_back_all_on_invalid_decision_and_leaves_no_files() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-batch-rollback");
        let conv = repo::conversation::create(&conn, "C03").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "one\n\ntwo\n",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let p1 = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "ONE"),
        )
        .unwrap();
        let input = ArtifactProposalBatchDecisionInput {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            base_version_id: doc.version_id.clone(),
            proposal_ids: vec![p1.id.clone(), "missing-proposal".into()],
            decisions: vec![
                ProposalDecisionEntry {
                    proposal_id: p1.id.clone(),
                    decision: "accept".into(),
                },
                ProposalDecisionEntry {
                    proposal_id: "missing-proposal".into(),
                    decision: "accept".into(),
                },
            ],
        };
        assert!(artifact_proposal_resolve_batch_inner(&conn, &dir, &input).is_err());
        let latest = repo::artifact::read(&conn, &dir, &doc.id, None).unwrap();
        assert_eq!(latest.version_id, doc.version_id);
        assert_eq!(latest.content, "one\n\ntwo\n");
        assert_eq!(repo::artifact::history(&conn, &doc.id).unwrap().len(), 1);
        let stored = repo::artifact::proposal_list(&conn, &conv.id, Some(&doc.id)).unwrap();
        assert_eq!(stored[0].status, crate::contract::ArtifactProposalStatus::Pending);
        let leaked: Vec<_> = std::fs::read_dir(dir.join("artifacts"))
            .map(|rd| rd.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(leaked.is_empty(), "回滚后不应遗留落盘文件: {leaked:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r2_03_c04_isolated_edits_skip_script_body_replace_attr_and_reject_event_nodes() {
        let html = r#"<div id="a">x</div><script>const s = "<span id=\"fake\">no</span>";</script><p id="p">hi</p>"#;
        let nodes = crate::artifact_preview::inspect_isolated_source_tree(html, false);
        assert!(nodes.iter().any(|n| n.tag == "script" && n.dynamic_readonly));
        assert!(
            !nodes.iter().any(|n| n.tag == "span"),
            "script 体内标签不得作为可编辑节点: {nodes:?}"
        );
        let div = nodes.iter().find(|n| n.tag == "div").unwrap();
        let edit = IsolatedEditOp {
            op: "setAttr".into(),
            text: None,
            attr_name: Some("id".into()),
            attr_value: Some("b".into()),
        };
        let out = crate::artifact_preview::apply_isolated_source_edits(
            html,
            false,
            &div.source_range,
            &div.node_fingerprint,
            std::slice::from_ref(&edit),
        )
        .unwrap();
        assert!(out.contains(r#"<div id="b">x</div>"#), "输出：{out}");
        assert!(!out.contains(r#"<div id="a""#));
        assert_eq!(out.matches("<div id=").count(), 1);
        // Applying setAttr again to the same range replaces rather than duplicating.
        let nodes_after = crate::artifact_preview::inspect_isolated_source_tree(&out, false);
        let div_after = nodes_after.iter().find(|n| n.tag == "div").unwrap();
        let edit2 = IsolatedEditOp {
            op: "setAttr".into(),
            text: None,
            attr_name: Some("id".into()),
            attr_value: Some("c".into()),
        };
        let out2 = crate::artifact_preview::apply_isolated_source_edits(
            &out,
            false,
            &div_after.source_range,
            &div_after.node_fingerprint,
            &[edit2],
        )
        .unwrap();
        assert!(out2.contains(r#"<div id="c">x</div>"#), "输出：{out2}");
        assert_eq!(out2.matches("<div id=").count(), 1);

        // Nodes carrying on* event handlers are dynamic and must be rejected.
        let event_html = r#"<button onclick="alert(1)" id="go">go</button>"#;
        let event_nodes = crate::artifact_preview::inspect_isolated_source_tree(event_html, false);
        let button = event_nodes.iter().find(|n| n.tag == "button").unwrap();
        let err = crate::artifact_preview::apply_isolated_source_edits(
            event_html,
            false,
            &button.source_range,
            &button.node_fingerprint,
            &[IsolatedEditOp {
                op: "setText".into(),
                text: Some("clicked".into()),
                attr_name: None,
                attr_value: None,
            }],
        )
        .unwrap_err();
        assert!(err.message.contains("on*"), "实得错误：{}", err.message);

        // SVG setAttr must stay valid XML without duplicate attributes.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect id="r1" width="10" height="10" fill="#000"/></svg>"##;
        let svg_nodes = crate::artifact_preview::inspect_isolated_source_tree(svg, true);
        let rect = svg_nodes.iter().find(|n| n.tag == "rect").unwrap();
        let svg_out = crate::artifact_preview::apply_isolated_source_edits(
            svg,
            true,
            &rect.source_range,
            &rect.node_fingerprint,
            &[
                IsolatedEditOp {
                    op: "setAttr".into(),
                    text: None,
                    attr_name: Some("id".into()),
                    attr_value: Some("r2".into()),
                },
                IsolatedEditOp {
                    op: "setAttr".into(),
                    text: None,
                    attr_name: Some("id".into()),
                    attr_value: Some("r3".into()),
                },
            ],
        )
        .unwrap();
        assert!(svg_out.contains(r#"id="r3""#), "输出：{svg_out}");
        assert_eq!(svg_out.matches(r#"id="r3""#).count(), 1);
        assert_eq!(svg_out.matches("id=").count(), 1);
        assert!(!svg_out.contains(r#"id="r1""#));
        assert!(svg_out.contains(r#"<svg xmlns="http://www.w3.org/2000/svg">"#));
    }

    #[test]
    fn q02r2_09_c03_region_annotations_validate_region_and_always_create_proposal() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-region");
        let conv = repo::conversation::create(&conn, "C03R").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "alpha\n",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let item = RegionAnnotationDraft {
            region: AnnotationRegion {
                x: 10.0,
                y: 20.0,
                width: 120.0,
                height: 48.0,
                label: Some("第1段".into()),
            },
            note: "改为正式标题".into(),
            proposed_fragment: None,
        };
        let created = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            vec![item],
        )
        .unwrap();
        assert_eq!(created.len(), 1);
        assert!(
            created[0].proposal_id.is_some(),
            "annotation note alone must be preserved as a no-op suggestion proposal, never a whole-doc overwrite"
        );

        // Stale base version must be rejected before writing anything.
        let stale = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            "stale-version",
            vec![RegionAnnotationDraft {
                region: AnnotationRegion {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                    label: None,
                },
                note: "note".into(),
                proposed_fragment: Some("x".into()),
            }],
        );
        assert!(stale.is_err());

        // Invalid second region rolls back the first item's proposal and annotation.
        let before_props: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_edit_proposals", [], |r| r.get(0))
            .unwrap();
        let before_anns: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_region_annotations", [], |r| r.get(0))
            .unwrap();
        let res = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            vec![
                RegionAnnotationDraft {
                    region: AnnotationRegion {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                        label: None,
                    },
                    note: "ok".into(),
                    proposed_fragment: None,
                },
                RegionAnnotationDraft {
                    region: AnnotationRegion {
                        x: 0.0,
                        y: 0.0,
                        width: 0.0,
                        height: 10.0,
                        label: None,
                    },
                    note: "bad".into(),
                    proposed_fragment: Some("x".into()),
                },
            ],
        );
        assert!(res.is_err());
        let after_props: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_edit_proposals", [], |r| r.get(0))
            .unwrap();
        let after_anns: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_region_annotations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before_props, after_props);
        assert_eq!(before_anns, after_anns);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r2_09_c01_visual_patch_embeds_real_asset_and_supports_second_version() {
        use crate::contract::{AssetKind, AssetParseStatus, CompositionVisualPatch, MessageRole, MessageStatus};
        use sha2::Digest as _;
        let conn = repo::test_conn();
        let dir = temp_dir("c01-asset");
        let conv = repo::conversation::create(&conn, "C01A").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "attach",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="8" height="8"/></svg>"#;
        let rel = "attachments/objects/aa/aa/c01-real.svg";
        std::fs::create_dir_all(dir.join("attachments/objects/aa/aa")).unwrap();
        std::fs::write(dir.join(rel), svg_bytes).unwrap();
        let sha = format!("{:x}", sha2::Sha256::digest(svg_bytes));
        let asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &sha,
                original_name: "real.svg",
                kind: AssetKind::Image,
                mime: "image/svg+xml",
                size_bytes: svg_bytes.len() as u64,
                relative_path: rel,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        repo::asset::attach_to_message(&conn, &msg.id, &asset.id, None, None, true).unwrap();
        let (resolved_svg, resolved_url) =
            resolve_visual_patch_assets(&conn, &dir, &conv.id, &asset.id).unwrap();
        assert_eq!(resolved_svg.as_deref(), Some(std::str::from_utf8(svg_bytes).unwrap()));
        assert!(resolved_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/svg+xml;base64,"));

        let content = r##"{"schemaVersion":1,"root":{"id":"page","type":"Page","children":[{"id":"pic","type":"Svg","content":"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"},{"id":"t1","type":"Text","text":"hello","size":"sm"}]}}"##;
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Composition,
            "C",
            content,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let patch = CompositionVisualPatch {
            node_ids: vec!["pic".into()],
            text: None,
            style_patch: None,
            asset_id: Some(asset.id.clone()),
        };
        let next = crate::artifact_spec::apply_visual_patch_with_assets(
            &doc.content,
            &patch,
            resolved_svg.as_deref(),
            resolved_url.as_deref(),
        )
        .unwrap();
        let v2 = repo::artifact::update_with_options(
            &conn,
            &dir,
            &doc.id,
            &doc.version_id,
            &next,
            None,
            "user",
            Some("替换为真实图片"),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(v2.version_number, 2);
        assert!(v2.content.contains("c01-real") || v2.content.contains("<rect width=\\\"8\\\""));
        assert!(v2.content.contains("<rect width=\\\"8\\\" height=\\\"8\\\"/>"));

        // Applying a second patch on the v2 base version works and maps size "md" -> "base".
        let patch2 = CompositionVisualPatch {
            node_ids: vec!["t1".into()],
            text: Some("updated".into()),
            style_patch: Some(serde_json::json!({"size": "md"})),
            asset_id: None,
        };
        let next2 = crate::artifact_spec::apply_visual_patch(&v2.content, &patch2).unwrap();
        let v3 = repo::artifact::update_with_options(
            &conn,
            &dir,
            &doc.id,
            &v2.version_id,
            &next2,
            None,
            "user",
            Some("v2 可视化补丁"),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(v3.version_number, 3);
        assert!(v3.content.contains("\"size\": \"base\""));
        assert!(resolve_visual_patch_assets(&conn, &dir, &conv.id, "missing-asset").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
