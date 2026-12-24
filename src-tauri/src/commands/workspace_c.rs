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

struct RegionNodeBox {
    id: String,
    depth: usize,
    is_leaf: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn region_node_rect(node: &Value) -> Option<(f64, f64, f64, f64)> {
    let rect = node.get("rect")?.as_object()?;
    let x = rect.get("x")?.as_f64()?;
    let y = rect.get("y")?.as_f64()?;
    let width = rect.get("width")?.as_f64()?;
    let height = rect.get("height")?.as_f64()?;
    if [x, y, width, height].iter().all(|v| v.is_finite()) && width > 0.0 && height > 0.0 {
        Some((x, y, width, height))
    } else {
        None
    }
}

fn region_gap_px(node: &Value) -> f64 {
    match node.get("gap").and_then(Value::as_str) {
        Some("sm") => 10.0,
        Some("lg") => 24.0,
        _ => 16.0,
    }
}

fn estimate_composition_header_height(node: &Value) -> f64 {
    let node_type = node.get("type").and_then(Value::as_str).unwrap_or("");
    match node_type {
        "Page" => {
            let has_header = node.get("title").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
                || node.get("subtitle").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
            if has_header { 72.0 } else { 0.0 }
        }
        "Section" => {
            let has_header = node.get("title").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty())
                || node.get("description").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
            if has_header { 48.0 } else { 0.0 }
        }
        _ => 0.0,
    }
}

fn estimate_composition_leaf_height(node: &Value) -> f64 {
    let node_type = node.get("type").and_then(Value::as_str).unwrap_or("");
    match node_type {
        "Heading" => 44.0,
        "Text" => {
            let len = node.get("text").and_then(Value::as_str).map(|s| s.chars().count()).unwrap_or(0) as f64;
            (40.0 + (len / 60.0).floor() * 20.0).clamp(40.0, 400.0)
        }
        "Markdown" => {
            let len = node.get("content").and_then(Value::as_str).map(|s| s.chars().count()).unwrap_or(0) as f64;
            (80.0 + (len / 80.0).floor() * 22.0).clamp(80.0, 900.0)
        }
        "Callout" => 84.0,
        "Quote" => 72.0,
        "Code" => {
            let lines = node.get("code").and_then(Value::as_str).map(|s| s.lines().count().max(1)).unwrap_or(1) as f64;
            (56.0 + lines * 18.0).clamp(72.0, 700.0)
        }
        "Badge" => 28.0,
        "Divider" => 24.0,
        "Icon" => 48.0,
        "List" => {
            let n = node.get("items").and_then(Value::as_array).map(Vec::len).unwrap_or(1) as f64;
            (36.0 + n * 28.0).clamp(52.0, 700.0)
        }
        "Timeline" => {
            let n = node.get("items").and_then(Value::as_array).map(Vec::len).unwrap_or(1) as f64;
            (36.0 + n * 48.0).clamp(64.0, 900.0)
        }
        "Steps" => {
            let n = node.get("items").and_then(Value::as_array).map(Vec::len).unwrap_or(1) as f64;
            (36.0 + n * 44.0).clamp(64.0, 900.0)
        }
        "Metric" => 92.0,
        "Progress" => 64.0,
        "Table" => {
            let rows = node.get("rows").and_then(Value::as_array).map(Vec::len).unwrap_or(0) as f64;
            (56.0 + rows * 28.0).clamp(84.0, 1200.0)
        }
        "Chart" => 280.0,
        "Svg" => node.get("height").and_then(Value::as_f64).unwrap_or(240.0).clamp(40.0, 1600.0),
        "Html" => 220.0,
        "Chat" | "ChatSnapshot" => 160.0,
        "Image" => 220.0,
        _ => 72.0,
    }
}

/// Deterministically estimates/flattens the rendered Composition tree into rectangles so region
/// annotations can select a real editable node by coordinates. Explicit `rect` metadata always
/// wins; otherwise a simple block/grid/stack layout estimate is used.
fn layout_composition_region_node(
    node: &Value,
    x: f64,
    y: f64,
    width: f64,
    depth: usize,
    boxes: &mut Vec<RegionNodeBox>,
) -> f64 {
    let node_type = node.get("type").and_then(Value::as_str).unwrap_or("");
    let explicit = region_node_rect(node);
    let children = node.get("children").and_then(Value::as_array);
    let is_container = matches!(node_type, "Page" | "Section" | "Grid" | "Stack") && children.is_some();
    let id = node.get("id").and_then(Value::as_str).unwrap_or("");
    if !is_container {
        let (bx, by, bw, bh) = explicit.unwrap_or((x, y, width, estimate_composition_leaf_height(node)));
        let bh = bh.max(1.0);
        if !id.is_empty() && node_type != "Page" {
            boxes.push(RegionNodeBox {
                id: id.to_owned(),
                depth,
                is_leaf: true,
                x: bx,
                y: by,
                width: bw.max(1.0),
                height: bh,
            });
        }
        return bh;
    }
    let pad = if node_type == "Page" { 28.0 } else { 0.0 };
    let (cx, cy, cw) = explicit
        .map(|(rx, ry, rw, _)| (rx, ry, rw))
        .unwrap_or((x, y, width));
    let header = estimate_composition_header_height(node);
    let inner_x = cx + pad;
    let inner_y = cy + pad + header;
    let inner_w = (cw - pad * 2.0).max(40.0);
    let children = children.expect("checked above");
    let gap = region_gap_px(node);
    let mut content_bottom = inner_y;
    if !children.is_empty() {
        match node_type {
            "Grid" => {
                let cols = node
                    .get("columns")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 4) as usize;
                let cell_w = ((inner_w - gap * cols.saturating_sub(1) as f64) / cols as f64).max(20.0);
                let mut row_y = inner_y;
                for chunk in children.chunks(cols) {
                    let mut row_h = 0.0f64;
                    for (col, child) in chunk.iter().enumerate() {
                        let child_x = inner_x + col as f64 * (cell_w + gap);
                        let h = layout_composition_region_node(child, child_x, row_y, cell_w, depth + 1, boxes);
                        row_h = row_h.max(h);
                    }
                    row_y += row_h + gap;
                }
                content_bottom = (row_y - gap).max(inner_y);
            }
            "Stack" if node.get("direction").and_then(Value::as_str) == Some("horizontal") => {
                let n = children.len() as f64;
                let child_w = ((inner_w - gap * (n - 1.0)) / n).max(20.0);
                let mut child_x = inner_x;
                let mut max_h = 0.0f64;
                for child in children {
                    let h = layout_composition_region_node(child, child_x, inner_y, child_w, depth + 1, boxes);
                    max_h = max_h.max(h);
                    child_x += child_w + gap;
                }
                content_bottom = inner_y + max_h;
            }
            _ => {
                let mut child_y = inner_y;
                for child in children {
                    let h = layout_composition_region_node(child, inner_x, child_y, inner_w, depth + 1, boxes);
                    child_y += h + gap;
                }
                content_bottom = (child_y - gap).max(inner_y);
            }
        }
    }
    let estimated_height = (content_bottom - cy + pad).max(1.0);
    let (bx, by, bw, bh) = explicit.unwrap_or((cx, cy, cw, estimated_height));
    let bh = bh.max(1.0);
    if !id.is_empty() && node_type != "Page" {
        boxes.push(RegionNodeBox {
            id: id.to_owned(),
            depth,
            is_leaf: false,
            x: bx,
            y: by,
            width: bw.max(1.0),
            height: bh,
        });
    }
    bh
}

fn resolve_composition_region_node(
    rendered: &Value,
    region: &AnnotationRegion,
    allowed_component_ids: Option<&std::collections::HashSet<String>>,
) -> AppResult<String> {
    let page_rect = region_node_rect(rendered);
    let (page_x, page_y, page_w) = page_rect
        .map(|(x, y, w, _)| (x, y, w.max(40.0)))
        .unwrap_or((0.0, 0.0, 800.0));
    let mut boxes = Vec::new();
    layout_composition_region_node(rendered, page_x, page_y, page_w, 0, &mut boxes);
    let candidates: Vec<&RegionNodeBox> = boxes
        .iter()
        .filter(|b| {
            b.is_leaf
                && allowed_component_ids.is_none_or(|ids| ids.contains(&b.id))
        })
        .collect();
    if candidates.is_empty() {
        return Err(AppError::invalid("Composition 中未找到可批注的可编辑节点"));
    }
    let (rx, ry, rw, rh) = (region.x, region.y, region.width, region.height);
    let mut best_overlap: Option<(&RegionNodeBox, f64)> = None;
    for b in &candidates {
        let overlap_w = ((b.x + b.width).min(rx + rw) - b.x.max(rx)).max(0.0);
        let overlap_h = ((b.y + b.height).min(ry + rh) - b.y.max(ry)).max(0.0);
        let area = overlap_w * overlap_h;
        if area > 0.0 {
            let better = match best_overlap {
                None => true,
                Some((cur, cur_area)) => {
                    area > cur_area + 1e-6
                        || ((area - cur_area).abs() <= 1e-6 && b.depth > cur.depth)
                }
            };
            if better {
                best_overlap = Some((b, area));
            }
        }
    }
    if let Some((b, _)) = best_overlap {
        return Ok(b.id.clone());
    }
    // Coordinate fallback: nearest editable node by center distance (never label/first-leaf guess).
    let rcx = rx + rw / 2.0;
    let rcy = ry + rh / 2.0;
    let mut nearest: Option<(&RegionNodeBox, f64)> = None;
    for b in &candidates {
        let dx = (b.x + b.width / 2.0) - rcx;
        let dy = (b.y + b.height / 2.0) - rcy;
        let dist2 = dx * dx + dy * dy;
        let better = match nearest {
            None => true,
            Some((cur, cur_dist)) => {
                dist2 < cur_dist - 1e-6
                    || ((dist2 - cur_dist).abs() <= 1e-6 && b.depth > cur.depth)
            }
        };
        if better {
            nearest = Some((b, dist2));
        }
    }
    nearest
        .map(|(b, _)| b.id.clone())
        .ok_or_else(|| AppError::invalid("Composition 中未找到可批注的可编辑节点"))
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
        // Bind every region annotation to a real, type-appropriate local target. Unsupported
        // artifact types are rejected instead of being treated as replaceable Markdown lines.
        let target: ArtifactEditTarget = match doc.r#type {
            ArtifactType::Composition => {
                let parsed: Value = serde_json::from_str(&doc.content)
                    .map_err(|e| AppError::invalid(format!("Composition JSON 无效：{e}")))?;
                let is_v2 = parsed.get("schemaVersion").and_then(Value::as_u64) == Some(2);
                let rendered = if is_v2 {
                    crate::artifact_spec::composer::rendered(&parsed)?
                } else {
                    parsed
                        .get("root")
                        .cloned()
                        .ok_or_else(|| AppError::invalid("Composition 缺少 root 节点"))?
                };
                let allowed_components: Option<std::collections::HashSet<String>> = if is_v2 {
                    Some(
                        parsed
                            .get("components")
                            .and_then(Value::as_object)
                            .map(|pool| pool.keys().cloned().collect())
                            .unwrap_or_default(),
                    )
                } else {
                    None
                };
                let node_id = resolve_composition_region_node(
                    &rendered,
                    &item.region,
                    allowed_components.as_ref(),
                )?;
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
            }
            ArtifactType::Markdown | ArtifactType::Html => {
                let line_count = doc.content.lines().count().max(1) as u32;
                let line = (((item.region.y.max(0.0) / 24.0).floor() as u32).saturating_add(1))
                    .clamp(1, line_count);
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
            }
            other => {
                return Err(AppError::invalid(format!(
                    "{} 作品不支持区域批注（仅支持 Markdown、HTML 与 Composition 的可定位区域）",
                    other
                )));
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
        let artifacts_dir = dir.join("artifacts");
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        let leaked: Vec<_> = std::fs::read_dir(&artifacts_dir)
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

    #[test]
    fn q02r5_07_region_annotations_map_by_artifact_type_and_reject_unsupported() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-region-types");
        let conv = repo::conversation::create(&conn, "C03 types").unwrap();
        let make_doc = |ty: ArtifactType, content: &str| {
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ty,
                "Doc",
                content,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let draft = |x: f64, y: f64, w: f64, h: f64, label: Option<&str>, fragment: Option<&str>| {
            RegionAnnotationDraft {
                region: AnnotationRegion {
                    x,
                    y,
                    width: w,
                    height: h,
                    label: label.map(str::to_owned),
                },
                note: "按区域修订".into(),
                proposed_fragment: fragment.map(str::to_owned),
            }
        };

        // Markdown/HTML keep paragraph-line mapping (y=24 -> line 2).
        let md = make_doc(ArtifactType::Markdown, "first line\nsecond line\nthird line\n");
        let md_created = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &md.id,
            &md.version_id,
            vec![draft(0.0, 24.0, 200.0, 40.0, None, Some("SECOND"))],
        )
        .unwrap();
        let md_prop = repo::artifact::proposal_get(&conn, &conv.id, md_created[0].proposal_id.as_deref().unwrap()).unwrap();
        assert_eq!(md_prop.target.kind, ArtifactTargetKind::MarkdownParagraph);
        assert_eq!(md_prop.target.start_line, Some(2));
        assert_eq!(md_prop.target.end_line, Some(2));

        let html = make_doc(ArtifactType::Html, "<h1>Title</h1>\n<p>Body</p>\n");
        let html_created = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &html.id,
            &html.version_id,
            vec![draft(0.0, 24.0, 200.0, 40.0, None, Some("<p>Changed</p>"))],
        )
        .unwrap();
        let html_prop = repo::artifact::proposal_get(&conn, &conv.id, html_created[0].proposal_id.as_deref().unwrap()).unwrap();
        assert_eq!(html_prop.target.kind, ArtifactTargetKind::MarkdownParagraph);
        assert_eq!(html_prop.target.start_line, Some(2));

        // Composition v2 maps region coordinates to the real rendered leaf node (explicit rect),
        // ignoring a misleading label and never falling back to the first leaf.
        let comp_content = r#"{
          "schemaVersion": 2,
          "components": {
            "01950000-0000-7000-8000-000000000001": {"name": "First", "type": "Text", "props": {"text": "First block", "rect": {"x": 0, "y": 0, "width": 200, "height": 100}}},
            "01950000-0000-7000-8000-000000000002": {"name": "Second", "type": "Text", "props": {"text": "Second block", "rect": {"x": 400, "y": 300, "width": 200, "height": 100}}}
          },
          "layout": {"id": "page", "type": "Page", "children": [
            {"ref": "01950000-0000-7000-8000-000000000001"},
            {"ref": "01950000-0000-7000-8000-000000000002"}
          ]},
          "tray": []
        }"#;
        let comp = make_doc(ArtifactType::Composition, comp_content);
        let comp_created = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &comp.id,
            &comp.version_id,
            vec![draft(420.0, 320.0, 30.0, 30.0, Some("First"), None)],
        )
        .unwrap();
        let comp_prop = repo::artifact::proposal_get(&conn, &conv.id, comp_created[0].proposal_id.as_deref().unwrap()).unwrap();
        assert_eq!(comp_prop.target.kind, ArtifactTargetKind::CompositionNode);
        assert_eq!(
            comp_prop.target.node_id.as_deref(),
            Some("01950000-0000-7000-8000-000000000002")
        );

        // Nearest-node coordinate fallback (region far from both boxes resolves to closest node).
        let comp_near = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &comp.id,
            &comp.version_id,
            vec![draft(-500.0, -500.0, 20.0, 20.0, Some("Second"), None)],
        )
        .unwrap();
        let near_prop = repo::artifact::proposal_get(&conn, &conv.id, comp_near[0].proposal_id.as_deref().unwrap()).unwrap();
        assert_eq!(
            near_prop.target.node_id.as_deref(),
            Some("01950000-0000-7000-8000-000000000001")
        );

        // Unsupported artifact types must be rejected without creating proposals/annotations.
        let custom_type: ArtifactType = "custom:note".parse().unwrap();
        let unsupported: Vec<(ArtifactType, &str)> = vec![
            (ArtifactType::Code, "fn main() {}"),
            (ArtifactType::Svg, r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="4" height="4"/></svg>"##),
            (
                ArtifactType::Chart,
                r#"{"schemaVersion":1,"kind":"bar","categories":["A"],"series":[{"name":"S","values":[1]}]}"#,
            ),
            (ArtifactType::Sheet, r#"{"rows":[]}"#),
            (ArtifactType::Slides, r#"{"pages":[]}"#),
            (ArtifactType::Image, r#"{"assetId":"a1"}"#),
            (custom_type, r#"{"title":"x"}"#),
        ];
        let before_props: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_edit_proposals", [], |r| r.get(0))
            .unwrap();
        let before_anns: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_region_annotations", [], |r| r.get(0))
            .unwrap();
        for (ty, content) in unsupported {
            let doc = make_doc(ty, content);
            let res = artifact_region_annotations_batch_inner(
                &conn,
                &dir,
                &conv.id,
                &doc.id,
                &doc.version_id,
                vec![draft(10.0, 10.0, 50.0, 20.0, None, Some("corrupting text"))],
            );
            let err = res.expect_err("unsupported artifact type must reject region annotation");
            assert!(err.message.contains("不支持区域批注"), "unexpected error: {}", err.message);
        }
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

    fn command_state<'a>(state: &'a crate::AppState) -> tauri::State<'a, crate::AppState> {
        assert_eq!(
            std::mem::size_of::<tauri::State<'static, crate::AppState>>(),
            std::mem::size_of::<&'static crate::AppState>()
        );
        assert_eq!(
            std::mem::align_of::<tauri::State<'static, crate::AppState>>(),
            std::mem::align_of::<&'static crate::AppState>()
        );
        unsafe {
            std::mem::transmute::<&'a crate::AppState, tauri::State<'a, crate::AppState>>(state)
        }
    }

    fn create_test_asset(
        conn: &rusqlite::Connection,
        dir: &std::path::Path,
        msg_id: &str,
        name: &str,
        mime: &str,
        bytes: &[u8],
        confirmed: bool,
    ) -> String {
        use crate::contract::{AssetKind, AssetParseStatus};
        use sha2::Digest as _;
        let sha = format!("{:x}", sha2::Sha256::digest(bytes));
        let rel = format!("attachments/objects/cc/cc/{name}");
        let abs = dir.join(&rel);
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&abs, bytes).unwrap();
        let asset = repo::asset::upsert_by_sha256(
            conn,
            repo::asset::UpsertAssetInput {
                sha256: &sha,
                original_name: name,
                kind: AssetKind::Image,
                mime,
                size_bytes: bytes.len() as u64,
                relative_path: &rel,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed,
            },
        )
        .unwrap();
        if confirmed {
            repo::asset::attach_to_message(conn, msg_id, &asset.id, None, None, true).unwrap();
        }
        asset.id
    }

    #[test]
    fn visual_patch_assets_reject_invalid_and_support_raster_mimes() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let dir = temp_dir("c01-assets-edge");
        let conv = repo::conversation::create(&conn, "C01E").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "attach",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let unconfirmed = create_test_asset(
            &conn,
            &dir,
            &msg.id,
            "unconfirmed.png",
            "image/png",
            b"unconfirmed-bytes",
            false,
        );
        let err = resolve_visual_patch_assets(&conn, &dir, &conv.id, &unconfirmed).unwrap_err();
        assert!(err.message.contains("尚未确认"), "{}", err.message);

        let big = vec![b'a'; 300 * 1024 + 1];
        let big_id =
            create_test_asset(&conn, &dir, &msg.id, "big.png", "image/png", &big, true);
        let err = resolve_visual_patch_assets(&conn, &dir, &conv.id, &big_id).unwrap_err();
        assert!(err.message.contains("体积过大"), "{}", err.message);

        let bad_utf8 = create_test_asset(
            &conn,
            &dir,
            &msg.id,
            "bad.svg",
            "image/svg+xml",
            &[0xff, 0xfe, 0xfd],
            true,
        );
        let err = resolve_visual_patch_assets(&conn, &dir, &conv.id, &bad_utf8).unwrap_err();
        assert!(err.message.contains("UTF-8"), "{}", err.message);

        let script_svg = create_test_asset(
            &conn,
            &dir,
            &msg.id,
            "script.svg",
            "image/svg+xml",
            b"<svg><script>alert(1)</script></svg>",
            true,
        );
        let err = resolve_visual_patch_assets(&conn, &dir, &conv.id, &script_svg).unwrap_err();
        assert!(err.message.contains("可执行脚本"), "{}", err.message);
        let js_svg = create_test_asset(
            &conn,
            &dir,
            &msg.id,
            "js.svg",
            "image/svg+xml",
            b"<svg><a href=\"javascript:alert(1)\"/></svg>",
            true,
        );
        assert!(resolve_visual_patch_assets(&conn, &dir, &conv.id, &js_svg).is_err());

        for (name, mime, bytes) in [
            ("a.png", " IMAGE/PNG ", &b"\x89PNG\r\n\x1a\n"[..]),
            ("b.jpg", "image/jpeg", &b"\xff\xd8\xff"[..]),
            ("c.jpeg", "image/jpg", &b"jpeg-bytes"[..]),
            ("d.webp", "image/webp", &b"RIFF....WEBP"[..]),
        ] {
            let id = create_test_asset(&conn, &dir, &msg.id, name, mime, bytes, true);
            let (svg, url) = resolve_visual_patch_assets(&conn, &dir, &conv.id, &id).unwrap();
            let svg = svg.unwrap();
            let url = url.unwrap();
            assert!(
                url.starts_with(&format!(
                    "data:{};base64,",
                    mime.trim().to_ascii_lowercase()
                )),
                "{url}"
            );
            assert!(svg.contains("<svg") && svg.contains(&url));
        }

        let gif = create_test_asset(
            &conn,
            &dir,
            &msg.id,
            "x.gif",
            "image/gif",
            b"GIF89a",
            true,
        );
        let err = resolve_visual_patch_assets(&conn, &dir, &conv.id, &gif).unwrap_err();
        assert!(err.message.contains("仅支持"), "{}", err.message);

        let other = repo::conversation::create(&conn, "Other").unwrap();
        let png = create_test_asset(
            &conn,
            &dir,
            &msg.id,
            "other.png",
            "image/png",
            b"other-png",
            true,
        );
        assert!(resolve_visual_patch_assets(&conn, &dir, &other.id, &png).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn composition_region_layout_and_estimators_cover_all_node_shapes() {
        use serde_json::json;
        assert!(region_node_rect(&json!({})).is_none());
        assert!(region_node_rect(&json!({"rect": 3})).is_none());
        assert!(region_node_rect(&json!({"rect": {"x": 1}})).is_none());
        assert!(region_node_rect(
            &json!({"rect": {"x": "1", "y": 0, "width": 1, "height": 1}})
        )
        .is_none());
        assert!(region_node_rect(
            &json!({"rect": {"x": 0, "y": 0, "width": 0, "height": 1}})
        )
        .is_none());
        assert!(region_node_rect(
            &json!({"rect": {"x": 0, "y": 0, "width": 1, "height": -1}})
        )
        .is_none());
        assert_eq!(
            region_node_rect(&json!({"rect": {"x": 1, "y": 2, "width": 3, "height": 4}})),
            Some((1.0, 2.0, 3.0, 4.0))
        );

        assert_eq!(region_gap_px(&json!({"gap": "sm"})), 10.0);
        assert_eq!(region_gap_px(&json!({"gap": "lg"})), 24.0);
        assert_eq!(region_gap_px(&json!({})), 16.0);

        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Page", "title": "T"})),
            72.0
        );
        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Page", "subtitle": "S"})),
            72.0
        );
        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Page", "title": "  "})),
            0.0
        );
        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Section", "title": "T"})),
            48.0
        );
        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Section", "description": "D"})),
            48.0
        );
        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Section"})),
            0.0
        );
        assert_eq!(
            estimate_composition_header_height(&json!({"type": "Grid"})),
            0.0
        );

        let h = |v: Value| estimate_composition_leaf_height(&v);
        assert_eq!(h(json!({"type": "Heading"})), 44.0);
        assert_eq!(h(json!({"type": "Text", "text": "x".repeat(120)})), 80.0);
        assert_eq!(
            h(json!({"type": "Text", "text": "x".repeat(100_000)})),
            400.0
        );
        assert_eq!(h(json!({"type": "Text"})), 40.0);
        assert_eq!(
            h(json!({"type": "Markdown", "content": "x".repeat(160)})),
            124.0
        );
        assert_eq!(
            h(json!({"type": "Markdown", "content": "x".repeat(100_000)})),
            900.0
        );
        assert_eq!(h(json!({"type": "Markdown"})), 80.0);
        assert_eq!(h(json!({"type": "Callout"})), 84.0);
        assert_eq!(h(json!({"type": "Quote"})), 72.0);
        assert_eq!(h(json!({"type": "Code", "code": "a\nb"})), 92.0);
        assert_eq!(h(json!({"type": "Code", "code": ""})), 74.0);
        assert_eq!(
            h(json!({"type": "Code", "code": "x\n".repeat(200)})),
            700.0
        );
        assert_eq!(h(json!({"type": "Code"})), 74.0);
        assert_eq!(h(json!({"type": "Badge"})), 28.0);
        assert_eq!(h(json!({"type": "Divider"})), 24.0);
        assert_eq!(h(json!({"type": "Icon"})), 48.0);
        assert_eq!(h(json!({"type": "List", "items": [1, 2]})), 92.0);
        assert_eq!(h(json!({"type": "List"})), 64.0);
        assert_eq!(h(json!({"type": "List", "items": vec![1; 100]})), 700.0);
        assert_eq!(h(json!({"type": "Timeline", "items": [1, 2]})), 132.0);
        assert_eq!(h(json!({"type": "Timeline"})), 84.0);
        assert_eq!(
            h(json!({"type": "Timeline", "items": vec![1; 100]})),
            900.0
        );
        assert_eq!(h(json!({"type": "Steps", "items": [1, 2]})), 124.0);
        assert_eq!(h(json!({"type": "Steps"})), 80.0);
        assert_eq!(h(json!({"type": "Steps", "items": vec![1; 100]})), 900.0);
        assert_eq!(h(json!({"type": "Metric"})), 92.0);
        assert_eq!(h(json!({"type": "Progress"})), 64.0);
        assert_eq!(h(json!({"type": "Table", "rows": [1, 2]})), 112.0);
        assert_eq!(h(json!({"type": "Table"})), 84.0);
        assert_eq!(h(json!({"type": "Table", "rows": vec![1; 100]})), 1200.0);
        assert_eq!(h(json!({"type": "Chart"})), 280.0);
        assert_eq!(h(json!({"type": "Svg"})), 240.0);
        assert_eq!(h(json!({"type": "Svg", "height": 10.0})), 40.0);
        assert_eq!(h(json!({"type": "Svg", "height": 5000.0})), 1600.0);
        assert_eq!(h(json!({"type": "Svg", "height": "bad"})), 240.0);
        assert_eq!(h(json!({"type": "Html"})), 220.0);
        assert_eq!(h(json!({"type": "Chat"})), 160.0);
        assert_eq!(h(json!({"type": "ChatSnapshot"})), 160.0);
        assert_eq!(h(json!({"type": "Image"})), 220.0);
        assert_eq!(h(json!({"type": "Mystery"})), 72.0);
        assert_eq!(h(json!({})), 72.0);

        let mut boxes = Vec::new();
        let leaf_h = layout_composition_region_node(
            &json!({"type": "Text", "text": "x"}),
            0.0,
            0.0,
            100.0,
            0,
            &mut boxes,
        );
        assert!(boxes.is_empty());
        assert_eq!(leaf_h, 40.0);
        let page_h = layout_composition_region_node(
            &json!({"id": "page-only", "type": "Page"}),
            0.0,
            0.0,
            100.0,
            0,
            &mut boxes,
        );
        assert!(boxes.is_empty());
        assert_eq!(page_h, 72.0);

        let tree = json!({
            "id": "page", "type": "Page", "title": "T",
            "rect": {"x": 0.0, "y": 0.0, "width": 600.0, "height": 800.0},
            "children": [
                {"id": "sec", "type": "Section", "title": "S",
                 "rect": {"x": 0.0, "y": 100.0, "width": 600.0, "height": 300.0},
                 "children": [
                    {"id": "a", "type": "Text", "text": "a",
                     "rect": {"x": 0.0, "y": 150.0, "width": 100.0, "height": 40.0}},
                    {"id": "b", "type": "Heading", "text": "b"}
                 ]},
                {"id": "grid", "type": "Grid", "columns": 2, "gap": "sm",
                 "children": [
                    {"id": "g1", "type": "Badge"},
                    {"id": "g2", "type": "Divider"},
                    {"id": "g3", "type": "Icon"}
                 ]},
                {"id": "hstack", "type": "Stack", "direction": "horizontal", "gap": "lg",
                 "children": [
                    {"id": "h1", "type": "Text", "text": "h"},
                    {"id": "h2", "type": "Text", "text": "h2"}
                 ]},
                {"id": "vstack", "type": "Stack", "children": [
                    {"id": "v1", "type": "Quote"}
                ]},
                {"id": "empty", "type": "Section", "children": []},
                {"id": "explicit", "type": "Section",
                 "rect": {"x": 5.0, "y": 5.0, "width": 50.0, "height": 50.0},
                 "children": [
                    {"id": "deep", "type": "Text", "text": "d",
                     "rect": {"x": 5.0, "y": 5.0, "width": 50.0, "height": 50.0}}
                 ]},
                {"id": "shallow", "type": "Text", "text": "s",
                 "rect": {"x": 5.0, "y": 5.0, "width": 50.0, "height": 50.0}}
            ]
        });
        let mut boxes = Vec::new();
        let total_h = layout_composition_region_node(&tree, 0.0, 0.0, 600.0, 0, &mut boxes);
        assert!(total_h > 0.0);
        let ids: std::collections::HashMap<&str, &RegionNodeBox> =
            boxes.iter().map(|b| (b.id.as_str(), b)).collect();
        assert!(!ids.contains_key("page"));
        assert!(ids.contains_key("sec") && !ids["sec"].is_leaf);
        assert!(ids.contains_key("a") && ids["a"].is_leaf);
        assert!(ids.contains_key("b") && ids["b"].is_leaf);
        assert!(ids.contains_key("grid") && !ids["grid"].is_leaf);
        assert!(ids.contains_key("g1") && ids["g1"].is_leaf);
        assert!(ids.contains_key("h1") && ids.contains_key("h2"));
        assert!(ids.contains_key("v1"));
        assert!(ids.contains_key("empty"));
        assert!(ids.contains_key("explicit") && !ids["explicit"].is_leaf);
        assert!(ids.contains_key("deep") && ids["deep"].depth == 2);
        assert!(ids.contains_key("shallow") && ids["shallow"].depth == 1);

        let mut boxes = Vec::new();
        layout_composition_region_node(
            &json!({"id": "g0", "type": "Grid", "children": [
                {"id": "c", "type": "Text", "text": "x"}
            ]}),
            0.0,
            0.0,
            100.0,
            0,
            &mut boxes,
        );
        assert!(boxes.iter().any(|b| b.id == "c"));
        let mut boxes = Vec::new();
        layout_composition_region_node(
            &json!({"id": "g5", "type": "Grid", "columns": 99, "children": [
                {"id": "c1", "type": "Text", "text": "x"},
                {"id": "c2", "type": "Text", "text": "x"},
                {"id": "c3", "type": "Text", "text": "x"},
                {"id": "c4", "type": "Text", "text": "x"},
                {"id": "c5", "type": "Text", "text": "x"}
            ]}),
            0.0,
            0.0,
            400.0,
            0,
            &mut boxes,
        );
        assert_eq!(boxes.iter().filter(|b| b.is_leaf).count(), 5);

        let region = |x: f64, y: f64, width: f64, height: f64| AnnotationRegion {
            x,
            y,
            width,
            height,
            label: None,
        };
        let rendered_no_rect = json!({
            "id": "page", "type": "Page", "children": [
                {"id": "only", "type": "Text", "text": "x",
                 "rect": {"x": 0, "y": 0, "width": 100, "height": 50}}
            ]
        });
        assert_eq!(
            resolve_composition_region_node(
                &rendered_no_rect,
                &region(10.0, 10.0, 10.0, 10.0),
                None
            )
            .unwrap(),
            "only"
        );
        let allowed: std::collections::HashSet<String> =
            ["only".to_owned()].into_iter().collect();
        assert_eq!(
            resolve_composition_region_node(
                &rendered_no_rect,
                &region(10.0, 10.0, 10.0, 10.0),
                Some(&allowed)
            )
            .unwrap(),
            "only"
        );
        let empty_allowed = std::collections::HashSet::new();
        assert!(resolve_composition_region_node(
            &rendered_no_rect,
            &region(10.0, 10.0, 10.0, 10.0),
            Some(&empty_allowed)
        )
        .is_err());
        assert!(resolve_composition_region_node(
            &json!({"id": "page", "type": "Page", "children": []}),
            &region(0.0, 0.0, 10.0, 10.0),
            None
        )
        .is_err());
        assert!(resolve_composition_region_node(
            &json!({"id": "page", "type": "Page", "children": [
                {"id": "", "type": "Text", "text": "x"}
            ]}),
            &region(0.0, 0.0, 10.0, 10.0),
            None
        )
        .is_err());

        let tie = json!({
            "id": "page", "type": "Page", "children": [
                {"id": "shallow", "type": "Text", "text": "s",
                 "rect": {"x": 5, "y": 5, "width": 50, "height": 50}},
                {"id": "sec", "type": "Section", "children": [
                    {"id": "deep", "type": "Text", "text": "d",
                     "rect": {"x": 5, "y": 5, "width": 50, "height": 50}}
                ]}
            ]
        });
        assert_eq!(
            resolve_composition_region_node(&tie, &region(5.0, 5.0, 50.0, 50.0), None)
                .unwrap(),
            "deep"
        );
        assert_eq!(
            resolve_composition_region_node(&tie, &region(2000.0, 2000.0, 10.0, 10.0), None)
                .unwrap(),
            "deep"
        );

        let overlap_order = json!({
            "id": "page", "type": "Page", "children": [
                {"id": "small", "type": "Text", "text": "s",
                 "rect": {"x": 0, "y": 0, "width": 10, "height": 10}},
                {"id": "big", "type": "Text", "text": "b",
                 "rect": {"x": 0, "y": 0, "width": 100, "height": 100}}
            ]
        });
        assert_eq!(
            resolve_composition_region_node(
                &overlap_order,
                &region(0.0, 0.0, 100.0, 100.0),
                None
            )
            .unwrap(),
            "big"
        );
        let overlap_big_first = json!({
            "id": "page", "type": "Page", "children": [
                {"id": "big", "type": "Text", "text": "b",
                 "rect": {"x": 0, "y": 0, "width": 100, "height": 100}},
                {"id": "small", "type": "Text", "text": "s",
                 "rect": {"x": 0, "y": 0, "width": 10, "height": 10}}
            ]
        });
        assert_eq!(
            resolve_composition_region_node(
                &overlap_big_first,
                &region(0.0, 0.0, 100.0, 100.0),
                None
            )
            .unwrap(),
            "big"
        );
        assert!(resolve_composition_region_node(
            &tree,
            &region(0.0, 0.0, 600.0, 800.0),
            None
        )
        .is_ok());
    }

    #[test]
    fn region_annotations_validate_inputs_and_composition_variants() {
        use rusqlite::params;
        use sha2::Digest as _;
        let conn = repo::test_conn();
        let dir = temp_dir("c03-validate");
        let conv = repo::conversation::create(&conn, "C03V").unwrap();
        let md = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "alpha\nbeta\n",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let draft = |x: f64,
                     y: f64,
                     w: f64,
                     h: f64,
                     note: &str,
                     fragment: Option<&str>| RegionAnnotationDraft {
            region: AnnotationRegion {
                x,
                y,
                width: w,
                height: h,
                label: None,
            },
            note: note.into(),
            proposed_fragment: fragment.map(str::to_owned),
        };
        assert!(artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &md.id,
            &md.version_id,
            vec![]
        )
        .is_err());
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &md.id,
            &md.version_id,
            vec![draft(0.0, 0.0, 10.0, 10.0, "   ", None)],
        )
        .unwrap_err();
        assert!(err.message.contains("批注说明不能为空"), "{}", err.message);
        for (x, y, w, h) in [
            (0.0, 0.0, 0.0, 10.0),
            (0.0, 0.0, 10.0, 0.0),
            (f64::NAN, 0.0, 10.0, 10.0),
            (0.0, f64::INFINITY, 10.0, 10.0),
            (0.0, 0.0, f64::NAN, 10.0),
            (0.0, 0.0, 10.0, f64::INFINITY),
            (2_000_000.0, 0.0, 10.0, 10.0),
            (0.0, -2_000_000.0, 10.0, 10.0),
            (0.0, 0.0, 2_000_000.0, 10.0),
            (0.0, 0.0, 10.0, 2_000_000.0),
        ] {
            let err = artifact_region_annotations_batch_inner(
                &conn,
                &dir,
                &conv.id,
                &md.id,
                &md.version_id,
                vec![draft(x, y, w, h, "note", None)],
            )
            .unwrap_err();
            assert!(
                err.message.contains("坐标或宽高不合法"),
                "{}",
                err.message
            );
        }
        let ok = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &md.id,
            &md.version_id,
            vec![draft(0.0, 1_000_000.0, 10.0, 10.0, "note", Some("replacement"))],
        )
        .unwrap();
        let prop = repo::artifact::proposal_get(
            &conn,
            &conv.id,
            ok[0].proposal_id.as_deref().unwrap(),
        )
        .unwrap();
        assert_eq!(prop.target.start_line, Some(2));

        let set_content = |doc: &crate::contract::ArtifactDocument, content: &str| {
            let sha = format!("{:x}", sha2::Sha256::digest(content.as_bytes()));
            conn.execute(
                "UPDATE artifact_versions SET content = ?1, file_path = NULL, sha256 = ?2 WHERE id = ?3",
                params![content, sha, doc.version_id],
            )
            .unwrap();
        };
        let make_comp = |title: &str| {
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Composition,
                title,
                r#"{"schemaVersion":1,"root":{"id":"page","type":"Page","children":[{"id":"n1","type":"Text","text":"hi"}]}}"#,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let bad_comp = make_comp("BadComp");
        set_content(&bad_comp, "not json");
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &bad_comp.id,
            &bad_comp.version_id,
            vec![draft(30.0, 30.0, 10.0, 10.0, "note", None)],
        )
        .unwrap_err();
        assert!(err.message.contains("Composition JSON 无效"), "{}", err.message);
        let no_root = make_comp("NoRoot");
        set_content(&no_root, r#"{"schemaVersion":1}"#);
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &no_root.id,
            &no_root.version_id,
            vec![draft(30.0, 30.0, 10.0, 10.0, "note", None)],
        )
        .unwrap_err();
        assert!(err.message.contains("缺少 root 节点"), "{}", err.message);
        let no_nodes = make_comp("NoNodes");
        set_content(
            &no_nodes,
            r#"{"schemaVersion":1,"root":{"id":"page","type":"Page","children":[]}}"#,
        );
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &no_nodes.id,
            &no_nodes.version_id,
            vec![draft(30.0, 30.0, 10.0, 10.0, "note", None)],
        )
        .unwrap_err();
        assert!(err.message.contains("未找到可批注"), "{}", err.message);

        let comp = make_comp("Comp");
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &comp.id,
            &comp.version_id,
            vec![draft(30.0, 30.0, 10.0, 10.0, "note", Some("{bad"))],
        )
        .unwrap_err();
        assert!(err.message.contains("合法节点 JSON"), "{}", err.message);
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &comp.id,
            &comp.version_id,
            vec![draft(
                30.0,
                30.0,
                10.0,
                10.0,
                "note",
                Some(r#"{"id":"other","type":"Text","text":"x"}"#),
            )],
        )
        .unwrap_err();
        assert!(err.message.contains("必须保留目标节点 id"), "{}", err.message);
        let created = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &comp.id,
            &comp.version_id,
            vec![draft(
                30.0,
                30.0,
                10.0,
                10.0,
                "note",
                Some(r#"{"id":"n1","type":"Text","text":"changed"}"#),
            )],
        )
        .unwrap();
        let prop = repo::artifact::proposal_get(
            &conn,
            &conv.id,
            created[0].proposal_id.as_deref().unwrap(),
        )
        .unwrap();
        assert_eq!(prop.target.node_id.as_deref(), Some("n1"));
        assert!(prop.proposed_fragment.contains("changed"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proposal_batch_handles_reject_keep_noop_fallback_and_validation_errors() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-batch-branches");
        let conv = repo::conversation::create(&conn, "C03B").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "alpha\nbeta\n",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let batch = |proposal_ids: Vec<&str>, decisions: Vec<(&str, &str)>, base: &str| {
            ArtifactProposalBatchDecisionInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                base_version_id: base.to_owned(),
                proposal_ids: proposal_ids.into_iter().map(str::to_owned).collect(),
                decisions: decisions
                    .into_iter()
                    .map(|(id, decision)| ProposalDecisionEntry {
                        proposal_id: id.to_owned(),
                        decision: decision.to_owned(),
                    })
                    .collect(),
            }
        };
        let stale = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec![], vec![], "stale-version"),
        )
        .unwrap_err();
        assert!(stale.message.contains("过期"), "{}", stale.message);

        let p1 = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "ALPHA"),
        )
        .unwrap();
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec![], vec![(&p1.id, "accept")], &doc.version_id),
        )
        .unwrap_err();
        assert!(err.message.contains("不在本次批处理列表中"), "{}", err.message);

        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec!["nope"], vec![("nope", "accept")], &doc.version_id),
        )
        .unwrap_err();
        assert!(err.message.contains("不存在"), "{}", err.message);

        conn.execute(
            "UPDATE artifact_edit_proposals SET status = 'rejected' WHERE id = ?1",
            [&p1.id],
        )
        .unwrap();
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec![&p1.id], vec![(&p1.id, "accept")], &doc.version_id),
        )
        .unwrap_err();
        assert!(err.message.contains("非待处理状态"), "{}", err.message);

        let p_bad_target = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "X"),
        )
        .unwrap();
        conn.execute(
            "UPDATE artifact_edit_proposals SET target_json = '{bad' WHERE id = ?1",
            [&p_bad_target.id],
        )
        .unwrap();
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(
                vec![&p_bad_target.id],
                vec![(&p_bad_target.id, "accept")],
                &doc.version_id,
            ),
        )
        .unwrap_err();
        assert!(err.message.contains("提案目标描述无效"), "{}", err.message);

        let p_rej = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "R"),
        )
        .unwrap();
        let rejected = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec![&p_rej.id], vec![(&p_rej.id, "reject")], &doc.version_id),
        )
        .unwrap();
        assert_eq!(rejected.rejected_ids, vec![p_rej.id.clone()]);
        assert!(rejected.applied_version_id.is_none());
        assert_eq!(
            repo::artifact::proposal_get(&conn, &conv.id, &p_rej.id)
                .unwrap()
                .status,
            crate::contract::ArtifactProposalStatus::Rejected
        );
        for ids in [vec!["missing-rej"], vec![p_rej.id.as_str()]] {
            let id = ids[0];
            let err = artifact_proposal_resolve_batch_inner(
                &conn,
                &dir,
                &batch(vec![id], vec![(id, "reject")], &doc.version_id),
            )
            .unwrap_err();
            assert!(err.message.contains("不存在或已被处理"), "{}", err.message);
        }

        let p_keep = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "K"),
        )
        .unwrap();
        let kept = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec![&p_keep.id], vec![(&p_keep.id, " keep ")], &doc.version_id),
        )
        .unwrap();
        assert_eq!(kept.kept_ids, vec![p_keep.id.clone()]);
        assert_eq!(
            repo::artifact::proposal_get(&conn, &conv.id, &p_keep.id)
                .unwrap()
                .status,
            crate::contract::ArtifactProposalStatus::Pending
        );
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(vec![&p_keep.id], vec![(&p_keep.id, "bogus")], &doc.version_id),
        )
        .unwrap_err();
        assert!(err.message.contains("不支持的提案决策"), "{}", err.message);

        let p_noop = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "alpha"),
        )
        .unwrap();
        let noop = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(
                vec![&p_noop.id],
                vec![(&p_noop.id, "accept")],
                &doc.version_id,
            ),
        )
        .unwrap();
        assert_eq!(noop.accepted_ids, vec![p_noop.id.clone()]);
        assert!(noop.applied_version_id.is_none());
        assert_eq!(
            repo::artifact::proposal_get(&conn, &conv.id, &p_noop.id)
                .unwrap()
                .status,
            crate::contract::ArtifactProposalStatus::Cancelled
        );
        assert_eq!(repo::artifact::history(&conn, &doc.id).unwrap().len(), 1);

        let p_fallback = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, "ALPHA2"),
        )
        .unwrap();
        conn.execute(
            "UPDATE artifact_edit_proposals SET change_summary = '   ' WHERE id = ?1",
            [&p_fallback.id],
        )
        .unwrap();
        let applied = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &batch(
                vec![&p_fallback.id],
                vec![(&p_fallback.id, " Accept ")],
                &doc.version_id,
            ),
        )
        .unwrap();
        assert!(applied.applied_version_id.is_some());
        let latest = repo::artifact::read(&conn, &dir, &doc.id, None).unwrap();
        assert!(latest.content.starts_with("ALPHA2"));
        assert_eq!(
            latest.change_summary.as_deref(),
            Some("批量接受修改提案")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proposal_batch_rejects_stale_proposal_base_and_accepts_v2_composition() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-batch-v2");
        let conv = repo::conversation::create(&conn, "C03V2").unwrap();
        let md = repo::artifact::create(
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
        let old_prop = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &md.id, &md.version_id, 1, "old"),
        )
        .unwrap();
        let md_v2 = repo::artifact::update(
            &conn,
            &dir,
            &md.id,
            &md.version_id,
            "beta\n",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &ArtifactProposalBatchDecisionInput {
                conversation_id: conv.id.clone(),
                artifact_id: md.id.clone(),
                base_version_id: md_v2.version_id.clone(),
                proposal_ids: vec![old_prop.id.clone()],
                decisions: vec![ProposalDecisionEntry {
                    proposal_id: old_prop.id.clone(),
                    decision: "accept".into(),
                }],
            },
        )
        .unwrap_err();
        assert!(err.message.contains("过期的基线版本"), "{}", err.message);

        let comp_content = r#"{
          "schemaVersion": 2,
          "components": {
            "01950000-0000-7000-8000-000000000001": {"name": "First", "type": "Text", "props": {"text": "First block", "rect": {"x": 0, "y": 0, "width": 200, "height": 100}}}
          },
          "layout": {"id": "page", "type": "Page", "children": [
            {"ref": "01950000-0000-7000-8000-000000000001"}
          ]},
          "tray": []
        }"#;
        let comp = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Composition,
            "Comp",
            comp_content,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let proposal = repo::artifact::proposal_create(
            &conn,
            &dir,
            &ArtifactEditProposalCreateInput {
                conversation_id: conv.id.clone(),
                artifact_id: comp.id.clone(),
                base_version_id: comp.version_id.clone(),
                target: ArtifactEditTarget {
                    kind: ArtifactTargetKind::CompositionNode,
                    node_id: Some("01950000-0000-7000-8000-000000000001".into()),
                    start_line: None,
                    end_line: None,
                    paragraph_index: None,
                    occurrence: None,
                    heading_path: Vec::new(),
                    preview_text: None,
                },
                proposed_fragment: r#"{"id":"01950000-0000-7000-8000-000000000001","type":"Text","text":"Changed","rect":{"x":0,"y":0,"width":200,"height":100}}"#.into(),
                proposed_title: None,
                change_summary: Some("更新组件".into()),
                request_id: None,
                call_id: None,
            },
        )
        .unwrap();
        let result = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &ArtifactProposalBatchDecisionInput {
                conversation_id: conv.id.clone(),
                artifact_id: comp.id.clone(),
                base_version_id: comp.version_id.clone(),
                proposal_ids: vec![proposal.id.clone()],
                decisions: vec![ProposalDecisionEntry {
                    proposal_id: proposal.id.clone(),
                    decision: "accept".into(),
                }],
            },
        )
        .unwrap();
        assert_eq!(result.accepted_ids, vec![proposal.id.clone()]);
        assert!(result.applied_version_id.is_some());
        let updated = repo::artifact::read(&conn, &dir, &comp.id, None).unwrap();
        assert!(updated.content.contains("Changed"), "{}", updated.content);
        assert_eq!(repo::artifact::history(&conn, &comp.id).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proposal_batch_rolls_back_cleans_large_file_on_concurrent_status_change() {
        let conn = repo::test_conn();
        let dir = temp_dir("c03-batch-cleanup");
        let conv = repo::conversation::create(&conn, "C03C").unwrap();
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
        let huge = "x".repeat(300 * 1024);
        let prop = repo::artifact::proposal_create(
            &conn,
            &dir,
            &markdown_proposal(&conv.id, &doc.id, &doc.version_id, 1, &huge),
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TRIGGER mark_applied AFTER INSERT ON artifact_versions BEGIN
               UPDATE artifact_edit_proposals SET status = 'applied'
               WHERE artifact_id = NEW.artifact_id AND status = 'pending';
             END;",
        )
        .unwrap();
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &ArtifactProposalBatchDecisionInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                base_version_id: doc.version_id.clone(),
                proposal_ids: vec![prop.id.clone()],
                decisions: vec![ProposalDecisionEntry {
                    proposal_id: prop.id.clone(),
                    decision: "accept".into(),
                }],
            },
        )
        .unwrap_err();
        assert!(err.message.contains("已被并发处理"), "{}", err.message);
        assert_eq!(repo::artifact::history(&conn, &doc.id).unwrap().len(), 1);
        assert_eq!(
            repo::artifact::read(&conn, &dir, &doc.id, None)
                .unwrap()
                .content,
            "alpha\n"
        );
        let leaked = std::fs::read_dir(dir.join("artifacts"))
            .map(|rd| rd.count())
            .unwrap_or(0);
        assert_eq!(leaked, 0, "rolled back large version file must be cleaned up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_c_command_wrappers_cover_visual_node_region_proposal_and_isolated_paths() {
        use crate::contract::{
            InMemoryCredentialStore, IsolatedVisualEditInput, SourceByteRange,
            VisualNodeOperation, VisualNodeRect,
        };
        use std::sync::Arc;
        let dir = temp_dir("c-wrappers");
        let mut state =
            crate::AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        state.data_dir = dir.clone();
        let (
            conv_id,
            comp_id,
            comp_version,
            md_id,
            md_version,
            asset_id,
            html_id,
            html_version,
            svg_id,
            svg_version,
        ) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "Wrap").unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                crate::contract::MessageRole::User,
                "attach",
                crate::contract::MessageStatus::Done,
                None,
            )
            .unwrap();
            let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="8" height="8"/></svg>"#;
            let asset_id = create_test_asset(
                &conn,
                &dir,
                &msg.id,
                "wrap.svg",
                "image/svg+xml",
                svg_bytes,
                true,
            );
            let content = r##"{"schemaVersion":1,"root":{"id":"page","type":"Page","children":[{"id":"pic","type":"Svg","content":"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"},{"id":"t1","type":"Text","text":"hello"}]}}"##;
            let comp = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Composition,
                "Comp",
                content,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let md = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                "Doc",
                "alpha\nbeta\n",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let html = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Html,
                "Html",
                r#"<div id="a">hello</div><p>world</p>"#,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let svg = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Svg,
                "Svg",
                r##"<svg xmlns="http://www.w3.org/2000/svg"><rect id="r1" width="10" height="10" fill="#000"/></svg>"##,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            (
                conv.id,
                comp.id,
                comp.version_id,
                md.id,
                md.version_id,
                asset_id,
                html.id,
                html.version_id,
                svg.id,
                svg.version_id,
            )
        };

        let patched = artifact_apply_visual_patch(
            command_state(&state),
            conv_id.clone(),
            comp_id.clone(),
            comp_version.clone(),
            CompositionVisualPatch {
                node_ids: vec!["pic".into()],
                text: None,
                style_patch: None,
                asset_id: Some(asset_id.clone()),
            },
        )
        .unwrap();
        assert_eq!(patched.version_number, 2);
        assert!(patched.content.contains("<rect"), "{}", patched.content);
        assert!(
            patched.content.contains(&format!("图片 {asset_id}")),
            "{}",
            patched.content
        );
        let patched_text = artifact_apply_visual_patch(
            command_state(&state),
            conv_id.clone(),
            comp_id.clone(),
            patched.version_id.clone(),
            CompositionVisualPatch {
                node_ids: vec!["t1".into()],
                text: Some("updated".into()),
                style_patch: None,
                asset_id: None,
            },
        )
        .unwrap();
        assert_eq!(patched_text.version_number, 3);
        assert!(patched_text.content.contains("updated"));
        let non_comp_err = artifact_apply_visual_patch(
            command_state(&state),
            conv_id.clone(),
            md_id.clone(),
            md_version.clone(),
            CompositionVisualPatch {
                node_ids: vec!["x".into()],
                text: None,
                style_patch: None,
                asset_id: None,
            },
        )
        .unwrap_err();
        assert!(non_comp_err.message.contains("仅适用于 Composition"));

        let resized = artifact_apply_node_ops(
            command_state(&state),
            conv_id.clone(),
            comp_id.clone(),
            patched_text.version_id.clone(),
            vec![VisualNodeOperation {
                op: "resize".into(),
                node_id: "t1".into(),
                parent_id: None,
                index: None,
                rect: Some(VisualNodeRect {
                    x: 10.0,
                    y: 20.0,
                    width: 120.0,
                    height: 40.0,
                }),
                locked: None,
            }],
        )
        .unwrap();
        assert_eq!(resized.version_number, 4);
        assert!(resized.content.contains("\"width\": 120.0") || resized.content.contains("\"width\":120.0"));
        let node_non_comp = artifact_apply_node_ops(
            command_state(&state),
            conv_id.clone(),
            md_id.clone(),
            md_version.clone(),
            vec![VisualNodeOperation {
                op: "lock".into(),
                node_id: "x".into(),
                parent_id: None,
                index: None,
                rect: None,
                locked: Some(true),
            }],
        )
        .unwrap_err();
        assert!(node_non_comp.message.contains("仅适用于 Composition"));

        let annotations = artifact_region_annotations_batch(
            command_state(&state),
            conv_id.clone(),
            md_id.clone(),
            md_version.clone(),
            vec![RegionAnnotationDraft {
                region: AnnotationRegion {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                    label: None,
                },
                note: "wrapper annotation".into(),
                proposed_fragment: Some("ALPHA".into()),
            }],
        )
        .unwrap();
        assert_eq!(annotations.len(), 1);
        let resolved = artifact_proposal_resolve_batch(
            command_state(&state),
            ArtifactProposalBatchDecisionInput {
                conversation_id: conv_id.clone(),
                artifact_id: md_id.clone(),
                base_version_id: md_version.clone(),
                proposal_ids: vec![annotations[0].proposal_id.clone().unwrap()],
                decisions: vec![ProposalDecisionEntry {
                    proposal_id: annotations[0].proposal_id.clone().unwrap(),
                    decision: "accept".into(),
                }],
            },
        )
        .unwrap();
        assert_eq!(resolved.accepted_ids.len(), 1);
        assert!(resolved.applied_version_id.is_some());

        let tree = artifact_isolated_inspect_tree(
            command_state(&state),
            conv_id.clone(),
            html_id.clone(),
            Some(html_version.clone()),
        )
        .unwrap();
        let div = tree.iter().find(|n| n.tag == "div").unwrap();
        let inspect_non_isolated = artifact_isolated_inspect_tree(
            command_state(&state),
            conv_id.clone(),
            md_id.clone(),
            None,
        )
        .unwrap_err();
        assert!(inspect_non_isolated.message.contains("仅支持对 HTML 或 SVG"));

        let nonce = artifact_isolated_issue_nonce(command_state(&state)).unwrap();
        assert!(!nonce.is_empty());
        let bad_nonce = artifact_isolated_apply_edits(
            command_state(&state),
            IsolatedVisualEditInput {
                conversation_id: conv_id.clone(),
                artifact_id: html_id.clone(),
                base_version_id: html_version.clone(),
                source_range: div.source_range.clone(),
                node_fingerprint: div.node_fingerprint.clone(),
                nonce: "forged".into(),
                operations: vec![IsolatedEditOp {
                    op: "setText".into(),
                    text: Some("changed".into()),
                    attr_name: None,
                    attr_value: None,
                }],
            },
        )
        .unwrap_err();
        assert!(bad_nonce.message.contains("nonce"));

        let nonce = artifact_isolated_issue_nonce(command_state(&state)).unwrap();
        let non_html_err = artifact_isolated_apply_edits(
            command_state(&state),
            IsolatedVisualEditInput {
                conversation_id: conv_id.clone(),
                artifact_id: md_id.clone(),
                base_version_id: md_version.clone(),
                source_range: SourceByteRange { start: 0, end: 1 },
                node_fingerprint: "x".into(),
                nonce,
                operations: vec![],
            },
        )
        .unwrap_err();
        assert!(non_html_err.message.contains("仅支持对 HTML 或 SVG"));

        let nonce = artifact_isolated_issue_nonce(command_state(&state)).unwrap();
        let edited = artifact_isolated_apply_edits(
            command_state(&state),
            IsolatedVisualEditInput {
                conversation_id: conv_id.clone(),
                artifact_id: html_id.clone(),
                base_version_id: html_version.clone(),
                source_range: div.source_range.clone(),
                node_fingerprint: div.node_fingerprint.clone(),
                nonce,
                operations: vec![IsolatedEditOp {
                    op: "setText".into(),
                    text: Some("changed".into()),
                    attr_name: None,
                    attr_value: None,
                }],
            },
        )
        .unwrap();
        assert_eq!(edited.version_number, 2);
        assert!(edited.content.contains("changed"));

        let svg_nodes = artifact_isolated_inspect_tree(
            command_state(&state),
            conv_id.clone(),
            svg_id.clone(),
            Some(svg_version.clone()),
        )
        .unwrap();
        let rect = svg_nodes.iter().find(|n| n.tag == "rect").unwrap();
        let nonce = artifact_isolated_issue_nonce(command_state(&state)).unwrap();
        let edited_svg = artifact_isolated_apply_edits(
            command_state(&state),
            IsolatedVisualEditInput {
                conversation_id: conv_id.clone(),
                artifact_id: svg_id.clone(),
                base_version_id: svg_version.clone(),
                source_range: rect.source_range.clone(),
                node_fingerprint: rect.node_fingerprint.clone(),
                nonce,
                operations: vec![IsolatedEditOp {
                    op: "setAttr".into(),
                    text: None,
                    attr_name: Some("id".into()),
                    attr_value: Some("r2".into()),
                }],
            },
        )
        .unwrap();
        assert_eq!(edited_svg.version_number, 2);
        assert!(edited_svg.content.contains(r#"id="r2""#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_annotation_insert_failure_and_proposal_query_failure_propagate() {
        use crate::contract::AnnotationRegion;
        let conn = repo::test_conn();
        let dir = temp_dir("c-error-branches");
        let conv = repo::conversation::create(&conn, "Errors").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "alpha\nbeta\n",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Force the annotation INSERT to fail after the proposal was created in the transaction.
        conn.execute_batch(
            "CREATE TRIGGER fail_annotation_insert BEFORE INSERT ON artifact_region_annotations
             BEGIN SELECT RAISE(ABORT, 'annotation insert failed'); END;",
        )
        .unwrap();
        let err = artifact_region_annotations_batch_inner(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            vec![RegionAnnotationDraft {
                region: AnnotationRegion {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                    label: None,
                },
                note: "note".into(),
                proposed_fragment: Some("ALPHA".into()),
            }],
        )
        .unwrap_err();
        assert!(!err.message.is_empty());
        conn.execute_batch("DROP TRIGGER fail_annotation_insert;").unwrap();

        // A missing proposal table surfaces as an error from the accept query.
        conn.execute_batch("DROP TABLE artifact_edit_proposals;").unwrap();
        let err = artifact_proposal_resolve_batch_inner(
            &conn,
            &dir,
            &ArtifactProposalBatchDecisionInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                base_version_id: doc.version_id.clone(),
                proposal_ids: vec!["p1".into()],
                decisions: vec![ProposalDecisionEntry {
                    proposal_id: "p1".into(),
                    decision: "accept".into(),
                }],
            },
        )
        .unwrap_err();
        assert!(!err.message.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
