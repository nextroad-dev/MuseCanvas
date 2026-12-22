//! Tauri commands for local attachment import, background parsing, cancellation,
//! preview/slice selection, send-budget checks, project-asset bindings, and cleanup.
//!
//! All DTOs match the frozen `src-tauri/src/contract.rs` types 1:1.

use crate::attachments::budget::{
    build_send_preview, enforce_send_preview, estimate_tokens_conservative, AttachmentLocator,
    SendPreviewItem, SliceSelection, VisionTarget,
};
use crate::attachments::extract::{
    extract_slice_sync, parse_preview_background, AssetPreview as InternalPreview, ParseRegistry,
};
use crate::attachments::limits::{sanitize_display_filename, validate_batch, MAX_BATCH_ITEMS};
use crate::attachments::parse_pdf;
use crate::attachments::sniff::{sniff_attachment, AssetKind as SniffKind};
use crate::attachments::store::{
    delete_object_if_present, read_local_file_safely, read_object_bytes, store_bytes,
    sweep_orphan_temps,
};
use crate::contract::{
    AppError, AppResult, AssetImportResult, AssetParseStatus, AssetPreview, AssetRecord,
    AssetReferenceImpact, AssetSendPreview, AssetSliceContent, AssetSliceSelector,
    ConversationAssetItem, ProjectAssetBinding, RejectedAssetImport,
};
use crate::repo::asset::{self, contract_to_sniff_kind, sniff_kind_to_contract, UpsertAssetInput};
use crate::AppState;
use base64::Engine;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

static PARSE_REGISTRY: LazyLock<Arc<ParseRegistry>> =
    LazyLock::new(|| Arc::new(ParseRegistry::new()));

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentBytesInput {
    pub original_name: String,
    pub base64_data: String,
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendPreviewSliceInput {
    pub asset_id: String,
    pub slice: AssetSliceSelector,
}

pub(crate) fn map_selector_to_internal(
    sniff_kind: SniffKind,
    sel: &AssetSliceSelector,
    bytes: &[u8],
) -> AppResult<SliceSelection> {
    if sel.include_as_image {
        if sniff_kind.is_image() {
            return Ok(SliceSelection::ImageFull { detail: None });
        }
        return Err(AppError::invalid(
            "当前构建未内置离线 PDF 页面渲染器，仅原生 PNG/JPEG/WebP 图片支持作为图像发送",
        ));
    }
    match sniff_kind {
        SniffKind::Png | SniffKind::Jpeg | SniffKind::Webp => {
            Ok(SliceSelection::ImageFull { detail: None })
        }
        SniffKind::Text | SniffKind::Markdown => Ok(SliceSelection::TextLines {
            start_line: sel.line_start.unwrap_or(1).max(1) as usize,
            end_line: sel.line_end.unwrap_or(200).max(1) as usize,
        }),
        SniffKind::Csv => Ok(SliceSelection::CsvRange {
            row_start: sel.row_start.unwrap_or(1).max(1) as usize,
            row_end: sel.row_end.unwrap_or(50).max(1) as usize,
            col_start: sel.col_start.unwrap_or(1).max(1) as usize,
            col_end: sel.col_end.unwrap_or(20).max(1) as usize,
        }),
        SniffKind::Pdf => Ok(SliceSelection::PdfPages {
            page_start: sel.page_start.unwrap_or(1).max(1) as usize,
            page_end: sel.page_end.unwrap_or(5).max(1) as usize,
        }),
        SniffKind::Xlsx => {
            let sheet_index = match sel.sheet_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => 0,
                Some(target) => {
                    let prev = crate::attachments::parse_xlsx::parse_preview(bytes, 1, None)?;
                    if let Some(found) = prev.sheets.iter().find(|s| s.name == target) {
                        found.index
                    } else if let Ok(idx) = target.parse::<usize>() {
                        if idx < prev.sheets.len() {
                            idx
                        } else {
                            return Err(AppError::invalid(format!(
                                "找不到指定的工作表序号：{target}（共 {} 张）",
                                prev.sheets.len()
                            )));
                        }
                    } else {
                        return Err(AppError::invalid(format!(
                            "找不到指定的工作表「{target}」"
                        )));
                    }
                }
            };
            Ok(SliceSelection::XlsxRange {
                sheet_index,
                row_start: sel.row_start.unwrap_or(1).max(1) as usize,
                row_end: sel.row_end.unwrap_or(50).max(1) as usize,
                col_start: sel.col_start.unwrap_or(1).max(1) as usize,
                col_end: sel.col_end.unwrap_or(20).max(1) as usize,
            })
        }
        SniffKind::Docx => Ok(SliceSelection::DocxParagraphs {
            para_start: sel.line_start.unwrap_or(1).max(1) as usize,
            para_end: sel.line_end.unwrap_or(40).max(1) as usize,
        }),
    }
}

fn summarize_preview(
    asset: AssetRecord,
    internal: &InternalPreview,
    bytes: Option<&[u8]>,
) -> AssetPreview {
    match internal {
        InternalPreview::Image { meta } => {
            let mut warnings = Vec::new();
            let image_data_url = bytes.and_then(|b| {
                if b.len() <= 2 * 1024 * 1024 {
                    Some(format!(
                        "data:{};base64,{}",
                        meta.mime,
                        base64::engine::general_purpose::STANDARD.encode(b)
                    ))
                } else {
                    warnings.push(
                        "图片体积超过 2 MiB，预览弹窗暂不内联显示缩略图；发送时将使用原始图片数据。"
                            .to_owned(),
                    );
                    None
                }
            });
            AssetPreview {
                asset,
                text_preview: None,
                page_count: None,
                sheet_names: Vec::new(),
                row_count: None,
                col_count: None,
                width: Some(meta.width),
                height: Some(meta.height),
                image_data_url,
                warnings,
            }
        }
        InternalPreview::Text { preview } | InternalPreview::Markdown { preview } => AssetPreview {
            asset,
            text_preview: Some(preview.sample_lines.join("\n")),
            page_count: None,
            sheet_names: Vec::new(),
            row_count: Some(preview.total_lines as u32),
            col_count: None,
            width: None,
            height: None,
            image_data_url: None,
            warnings: preview.warnings.clone(),
        },
        InternalPreview::Csv { preview } => AssetPreview {
            asset,
            text_preview: Some(
                std::iter::once(preview.headers.join(", "))
                    .chain(preview.sample_rows.iter().map(|r| r.join(", ")))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            page_count: None,
            sheet_names: Vec::new(),
            row_count: Some(preview.total_rows as u32),
            col_count: Some(preview.total_cols as u32),
            width: None,
            height: None,
            image_data_url: None,
            warnings: preview.warnings.clone(),
        },
        InternalPreview::Pdf { preview } => {
            let mut warnings = preview.warnings.clone();
            if let Some(msg) = &preview.message {
                warnings.push(msg.clone());
            }
            AssetPreview {
                asset,
                text_preview: Some(
                    preview
                        .pages
                        .iter()
                        .take(3)
                        .map(|p| format!("[第 {} 页] {}", p.page, p.sample_text))
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                ),
                page_count: Some(preview.page_count as u32),
                sheet_names: Vec::new(),
                row_count: None,
                col_count: None,
                width: None,
                height: None,
                image_data_url: None,
                warnings,
            }
        }
        InternalPreview::Xlsx { preview } => {
            let text_preview = if preview.sheets.len() <= 1 {
                preview.sheets.first().map(|s| {
                    s.sample_rows
                        .iter()
                        .map(|r| r.join(" | "))
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            } else {
                Some(
                    preview
                        .sheets
                        .iter()
                        .map(|s| {
                            let header = format!(
                                "[工作表「{}」· {} 行 × {} 列]",
                                s.name, s.row_count, s.col_count
                            );
                            let sample = s
                                .sample_rows
                                .iter()
                                .take(5)
                                .map(|r| r.join(" | "))
                                .collect::<Vec<_>>()
                                .join("\n");
                            if sample.is_empty() {
                                header
                            } else {
                                format!("{header}\n{sample}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                )
            };
            AssetPreview {
                asset,
                text_preview,
                page_count: None,
                sheet_names: preview.sheets.iter().map(|s| s.name.clone()).collect(),
                row_count: preview.sheets.first().map(|s| s.row_count as u32),
                col_count: preview.sheets.first().map(|s| s.col_count as u32),
                width: None,
                height: None,
                image_data_url: None,
                warnings: preview.warnings.clone(),
            }
        }
        InternalPreview::Docx { preview } => AssetPreview {
            asset,
            text_preview: Some(
                preview
                    .sample_paragraphs
                    .iter()
                    .map(|p| p.text.clone())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            ),
            page_count: None,
            sheet_names: Vec::new(),
            row_count: Some(preview.total_paragraphs as u32),
            col_count: None,
            width: None,
            height: None,
            image_data_url: None,
            warnings: preview.warnings.clone(),
        },
    }
}

async fn ingest_one_bytes(
    state: &AppState,
    job_id: String,
    raw_name: &str,
    bytes: Vec<u8>,
    confirmed: bool,
) -> AppResult<AssetRecord> {
    let original_name = sanitize_display_filename(raw_name);
    let sniff = sniff_attachment(&bytes, &original_name)?;
    let stored = store_bytes(&state.data_dir, &bytes, sniff.kind)?;
    let parse_res = parse_preview_background(
        PARSE_REGISTRY.clone(),
        job_id,
        bytes,
        sniff.kind,
        original_name.clone(),
    )
    .await;

    let (parse_status, parse_error, meta_value) = match parse_res {
        Ok(preview) => {
            let (status, err) = match &preview {
                InternalPreview::Pdf { preview: p } => match p.status {
                    parse_pdf::PdfParseStatus::Ok => (AssetParseStatus::Parsed, None),
                    parse_pdf::PdfParseStatus::Encrypted
                    | parse_pdf::PdfParseStatus::ScannedNoText => {
                        (AssetParseStatus::Unsupported, p.message.clone())
                    }
                },
                _ => (AssetParseStatus::Parsed, None),
            };
            let meta = serde_json::to_value(&preview).ok();
            (status, err, meta)
        }
        Err(err) => {
            let conn = state
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            let existing = asset::get_by_sha256(&conn, &stored.sha256).ok().flatten();
            if existing.is_none() {
                drop(conn);
                let _ = delete_object_if_present(&state.data_dir, &stored.relative_path);
            }
            return Err(err);
        }
    };

    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::upsert_by_sha256(
        &conn,
        UpsertAssetInput {
            sha256: &stored.sha256,
            original_name: &original_name,
            kind: sniff_kind_to_contract(sniff.kind),
            mime: sniff.mime,
            size_bytes: stored.size_bytes,
            relative_path: &stored.relative_path,
            parse_status,
            parse_error: parse_error.as_deref(),
            meta: meta_value.as_ref(),
            confirmed,
        },
    )
}

#[tauri::command]
pub async fn attachment_import(
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
    job_id: Option<String>,
    confirmed: Option<bool>,
) -> AppResult<AssetImportResult> {
    if paths.len() > MAX_BATCH_ITEMS {
        return Err(AppError::invalid(format!(
            "单次最多导入 {MAX_BATCH_ITEMS} 个附件（当前 {} 个）",
            paths.len()
        )));
    }
    let mut loaded: Vec<(String, Vec<u8>)> = Vec::with_capacity(paths.len());
    let mut sizes = Vec::with_capacity(paths.len());
    let mut rejected = Vec::new();
    for raw_path in &paths {
        let p = PathBuf::from(raw_path);
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment")
            .to_owned();
        match read_local_file_safely(&p) {
            Ok(bytes) => {
                sizes.push(bytes.len() as u64);
                loaded.push((name, bytes));
            }
            Err(err) => rejected.push(RejectedAssetImport {
                name,
                reason: err.message,
            }),
        }
    }
    if !sizes.is_empty() {
        validate_batch(&sizes)?;
    }

    let batch_job = job_id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let mut assets = Vec::new();
    for (idx, (name, bytes)) in loaded.into_iter().enumerate() {
        let item_job = format!("{batch_job}:{idx}");
        match ingest_one_bytes(&state, item_job, &name, bytes, confirmed.unwrap_or(false)).await {
            Ok(rec) => assets.push(rec),
            Err(err) => rejected.push(RejectedAssetImport {
                name,
                reason: err.message,
            }),
        }
    }
    Ok(AssetImportResult { assets, rejected })
}

#[tauri::command]
pub async fn attachment_import_bytes(
    state: tauri::State<'_, AppState>,
    items: Vec<AttachmentBytesInput>,
    job_id: Option<String>,
) -> AppResult<AssetImportResult> {
    if items.len() > MAX_BATCH_ITEMS {
        return Err(AppError::invalid(format!(
            "单次最多导入 {MAX_BATCH_ITEMS} 个附件（当前 {} 个）",
            items.len()
        )));
    }
    let mut decoded = Vec::with_capacity(items.len());
    let mut sizes = Vec::with_capacity(items.len());
    let mut rejected = Vec::new();
    for item in items {
        match base64::engine::general_purpose::STANDARD.decode(item.base64_data.trim()) {
            Ok(bytes) => {
                sizes.push(bytes.len() as u64);
                decoded.push((item.original_name, bytes, item.confirmed));
            }
            Err(e) => rejected.push(RejectedAssetImport {
                name: item.original_name,
                reason: format!("Base64 解码失败：{e}"),
            }),
        }
    }
    if !sizes.is_empty() {
        validate_batch(&sizes)?;
    }

    let batch_job = job_id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let mut assets = Vec::new();
    for (idx, (name, bytes, confirmed)) in decoded.into_iter().enumerate() {
        let item_job = format!("{batch_job}:{idx}");
        match ingest_one_bytes(&state, item_job, &name, bytes, confirmed).await {
            Ok(rec) => assets.push(rec),
            Err(err) => rejected.push(RejectedAssetImport {
                name,
                reason: err.message,
            }),
        }
    }
    Ok(AssetImportResult { assets, rejected })
}

#[tauri::command]
pub fn attachment_cancel_parse(job_id: String) -> AppResult<bool> {
    Ok(PARSE_REGISTRY.cancel(&job_id))
}

#[tauri::command]
pub async fn attachment_preview(
    state: tauri::State<'_, AppState>,
    asset_id: String,
) -> AppResult<AssetPreview> {
    let (record, rel_path, sniff_kind) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        let (rec, rel) = asset::get_with_path(&conn, &asset_id)?;
        let kind = contract_to_sniff_kind(rec.kind, &rec.mime)?;
        (rec, rel, kind)
    };
    let bytes = read_object_bytes(&state.data_dir, &rel_path, &record.sha256)?;
    let internal = parse_preview_background(
        PARSE_REGISTRY.clone(),
        format!("preview:{asset_id}"),
        bytes.clone(),
        sniff_kind,
        record.original_name.clone(),
    )
    .await?;
    Ok(summarize_preview(record, &internal, Some(&bytes)))
}

#[tauri::command]
pub async fn attachment_extract_slice(
    state: tauri::State<'_, AppState>,
    asset_id: String,
    slice: AssetSliceSelector,
) -> AppResult<AssetSliceContent> {
    let (record, rel_path, sniff_kind) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        let (rec, rel) = asset::get_with_path(&conn, &asset_id)?;
        let kind = contract_to_sniff_kind(rec.kind, &rec.mime)?;
        (rec, rel, kind)
    };
    let bytes = read_object_bytes(&state.data_dir, &rel_path, &record.sha256)?;
    let selection = map_selector_to_internal(sniff_kind, &slice, &bytes)?;
    let orig_name = record.original_name.clone();
    let extracted = tokio::task::spawn_blocking(move || {
        extract_slice_sync(&bytes, sniff_kind, &orig_name, &selection, None)
    })
    .await
    .map_err(|e| AppError::internal(format!("提取切片失败：{e}")))??;

    let byte_size = extracted
        .text_content
        .as_deref()
        .map_or(extracted.image_bytes, str::len);
    Ok(AssetSliceContent {
        asset_id: record.id,
        sha256: record.sha256,
        original_name: record.original_name,
        kind: record.kind,
        slice,
        text: extracted.text_content,
        estimated_tokens: estimate_tokens_conservative(extracted.char_count) as u32,
        byte_size,
        locator: serde_json::to_value(&extracted.locator).unwrap_or(serde_json::Value::Null),
        warnings: extracted.warnings,
    })
}

#[tauri::command]
pub async fn attachment_build_send_preview(
    state: tauri::State<'_, AppState>,
    target: VisionTarget,
    slices: Vec<SendPreviewSliceInput>,
    budget_chars: Option<usize>,
) -> AppResult<AssetSendPreview> {
    let mut internal_items = Vec::with_capacity(slices.len());
    let mut dto_slices = Vec::with_capacity(slices.len());
    let mut all_warnings = Vec::new();
    let mut total_bytes = 0usize;

    for entry in slices {
        let (record, rel_path, sniff_kind) = {
            let conn = state
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            let (rec, rel) = asset::get_with_path(&conn, &entry.asset_id)?;
            let kind = contract_to_sniff_kind(rec.kind, &rec.mime)?;
            (rec, rel, kind)
        };
        let bytes = read_object_bytes(&state.data_dir, &rel_path, &record.sha256)?;
        let selection = map_selector_to_internal(sniff_kind, &entry.slice, &bytes)?;
        let orig_name = record.original_name.clone();
        let extracted = tokio::task::spawn_blocking(move || {
            extract_slice_sync(&bytes, sniff_kind, &orig_name, &selection, None)
        })
        .await
        .map_err(|e| AppError::internal(format!("构建发送预览失败：{e}")))??;

        let est_tokens = estimate_tokens_conservative(extracted.char_count);
        let byte_size = extracted
            .text_content
            .as_deref()
            .map_or(extracted.image_bytes, str::len);
        total_bytes += byte_size;
        all_warnings.extend(extracted.warnings.iter().cloned());

        dto_slices.push(AssetSliceContent {
            asset_id: record.id.clone(),
            sha256: record.sha256.clone(),
            original_name: record.original_name.clone(),
            kind: record.kind,
            slice: entry.slice,
            text: extracted.text_content.clone(),
            estimated_tokens: est_tokens as u32,
            byte_size,
            locator: serde_json::to_value(&extracted.locator).unwrap_or(serde_json::Value::Null),
            warnings: extracted.warnings.clone(),
        });

        internal_items.push(SendPreviewItem {
            asset_id: record.id,
            original_name: record.original_name,
            kind: sniff_kind,
            sha256: record.sha256,
            is_image: extracted.is_image,
            locator: extracted.locator,
            text_content: extracted.text_content,
            char_count: extracted.char_count,
            estimated_tokens: est_tokens,
            image_bytes: extracted.image_bytes,
            warnings: extracted.warnings,
        });
    }

    let evaluated = build_send_preview(&target, internal_items, budget_chars);
    all_warnings.dedup();
    Ok(AssetSendPreview {
        model_id: evaluated.target_model_id,
        model_vision_state: evaluated.vision.state,
        slices: dto_slices,
        total_bytes,
        estimated_tokens: evaluated.estimated_tokens as u32,
        budget_limit_tokens: estimate_tokens_conservative(evaluated.budget_chars) as u32,
        over_budget: evaluated.over_budget,
        warnings: all_warnings,
        blocked_reason: evaluated.blocked_reason,
    })
}

#[tauri::command]
pub fn attachment_list_project(
    state: tauri::State<'_, AppState>,
    project_id: String,
) -> AppResult<Vec<ProjectAssetBinding>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::list_for_project(&conn, &project_id)
}

#[tauri::command]
pub fn attachment_attach_project(
    state: tauri::State<'_, AppState>,
    project_id: String,
    asset_id: String,
    display_name: Option<String>,
    selected_slice: Option<AssetSliceSelector>,
    selected_for_context: Option<bool>,
) -> AppResult<ProjectAssetBinding> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::attach_to_project(
        &conn,
        &project_id,
        &asset_id,
        display_name.as_deref(),
        selected_slice.as_ref(),
        selected_for_context.unwrap_or(false),
    )
}

#[tauri::command]
pub fn attachment_detach_project(
    state: tauri::State<'_, AppState>,
    project_id: String,
    asset_id: String,
) -> AppResult<AssetReferenceImpact> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::detach_from_project(&conn, &project_id, &asset_id)
}

#[tauri::command]
pub fn attachment_reference_impact(
    state: tauri::State<'_, AppState>,
    asset_id: String,
) -> AppResult<AssetReferenceImpact> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::get_reference_impact(&conn, &asset_id)
}

#[tauri::command]
pub fn attachment_delete_if_unreferenced(
    state: tauri::State<'_, AppState>,
    asset_id: String,
) -> AppResult<bool> {
    let rel_to_remove = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        asset::remove_row_if_unreferenced(&conn, &asset_id)?
    };
    if let Some(rel) = rel_to_remove {
        delete_object_if_present(&state.data_dir, &rel)?;
        let _ = sweep_orphan_temps(&state.data_dir);
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub fn attachment_render_pdf_page_image(
    state: tauri::State<'_, AppState>,
    asset_id: String,
    page: usize,
) -> AppResult<Vec<u8>> {
    let (record, rel_path) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        asset::get_with_path(&conn, &asset_id)?
    };
    let bytes = read_object_bytes(&state.data_dir, &rel_path, &record.sha256)?;
    parse_pdf::render_pdf_page_image(&bytes, page)
}

#[tauri::command]
pub fn attachment_build_citation(
    state: tauri::State<'_, AppState>,
    asset_id: String,
    locator: AttachmentLocator,
    snippet: String,
    local_label: String,
    warnings: Option<Vec<String>>,
) -> AppResult<crate::attachments::budget::AssetCitation> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::build_attachment_citation(
        &conn,
        &asset_id,
        &locator,
        &snippet,
        &local_label,
        warnings.unwrap_or_default(),
    )
}

#[tauri::command]
pub fn attachment_list_conversation(
    state: tauri::State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ConversationAssetItem>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::list_authorized_for_conversation(&conn, &conversation_id)
}

#[tauri::command]
pub fn attachment_revoke_conversation(
    state: tauri::State<'_, AppState>,
    conversation_id: String,
    asset_id: String,
) -> AppResult<bool> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::revoke_for_conversation(&conn, &conversation_id, &asset_id)
}

#[tauri::command]
pub async fn attachment_pick_files(app: tauri::AppHandle) -> AppResult<Vec<String>> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter(
            "受支持的附件",
            &[
                "png", "jpg", "jpeg", "webp", "txt", "log", "md", "markdown", "csv", "tsv", "pdf",
                "xlsx", "docx",
            ],
        )
        .pick_files(move |paths| {
            let _ = tx.send(paths);
        });

    let picked = rx
        .await
        .map_err(|_| AppError::internal("文件选择对话框意外关闭"))?;
    let Some(list) = picked else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(list.len());
    for file_path in list {
        if let Ok(path) = file_path.into_path() {
            if let Some(s) = path.to_str() {
                out.push(s.to_owned());
            }
        }
    }
    Ok(out)
}

/// Validates and enforces a send-budget preview before dispatching a request.
pub fn ensure_send_allowed(
    preview: &crate::attachments::budget::SendBudgetPreview,
) -> AppResult<()> {
    enforce_send_preview(preview)
}

#[tauri::command]
pub fn capture_screen_region(
    state: tauri::State<'_, AppState>,
    request: crate::contract::ScreenCaptureRequest,
) -> AppResult<crate::contract::ScreenCaptureStageResult> {
    crate::attachments::capture::stage_capture_region(
        &state.data_dir,
        &request.region,
        request.png_base64.as_deref(),
    )
}

#[tauri::command]
pub fn capture_commit_annotated(
    state: tauri::State<'_, AppState>,
    annotation: crate::contract::ScreenCaptureAnnotation,
    flattened_png_base64: Option<String>,
) -> AppResult<crate::contract::ScreenCaptureCommitResult> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    crate::attachments::capture::commit_annotated_capture(
        &conn,
        &state.data_dir,
        &annotation,
        flattened_png_base64.as_deref(),
    )
}

#[tauri::command]
pub fn capture_cancel_temp(
    state: tauri::State<'_, AppState>,
    temp_id: String,
) -> AppResult<bool> {
    crate::attachments::capture::cancel_temp_capture(&state.data_dir, &temp_id)
}
