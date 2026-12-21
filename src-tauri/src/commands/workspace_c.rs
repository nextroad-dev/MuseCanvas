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
}
