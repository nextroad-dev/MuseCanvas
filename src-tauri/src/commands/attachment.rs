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
    attachment_import_impl(&state, paths, job_id, confirmed).await
}

async fn attachment_import_impl(
    state: &AppState,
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
        match ingest_one_bytes(state, item_job, &name, bytes, confirmed.unwrap_or(false)).await {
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
    attachment_import_bytes_impl(&state, items, job_id).await
}

async fn attachment_import_bytes_impl(
    state: &AppState,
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
        match ingest_one_bytes(state, item_job, &name, bytes, confirmed).await {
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
    Ok(attachment_cancel_parse_impl(&job_id))
}

fn attachment_cancel_parse_impl(job_id: &str) -> bool {
    PARSE_REGISTRY.cancel(job_id)
}

#[tauri::command]
pub async fn attachment_preview(
    state: tauri::State<'_, AppState>,
    asset_id: String,
) -> AppResult<AssetPreview> {
    attachment_preview_impl(&state, &asset_id).await
}

async fn attachment_preview_impl(state: &AppState, asset_id: &str) -> AppResult<AssetPreview> {
    let (record, rel_path, sniff_kind) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        let (rec, rel) = asset::get_with_path(&conn, asset_id)?;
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
    attachment_extract_slice_impl(&state, asset_id, slice).await
}

async fn attachment_extract_slice_impl(
    state: &AppState,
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
    attachment_build_send_preview_impl(&state, target, slices, budget_chars).await
}

async fn attachment_build_send_preview_impl(
    state: &AppState,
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
    attachment_list_project_impl(&state, &project_id)
}

fn attachment_list_project_impl(
    state: &AppState,
    project_id: &str,
) -> AppResult<Vec<ProjectAssetBinding>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::list_for_project(&conn, project_id)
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
    attachment_attach_project_impl(
        &state,
        &project_id,
        &asset_id,
        display_name.as_deref(),
        selected_slice.as_ref(),
        selected_for_context.unwrap_or(false),
    )
}

fn attachment_attach_project_impl(
    state: &AppState,
    project_id: &str,
    asset_id: &str,
    display_name: Option<&str>,
    selected_slice: Option<&AssetSliceSelector>,
    selected_for_context: bool,
) -> AppResult<ProjectAssetBinding> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::attach_to_project(
        &conn,
        project_id,
        asset_id,
        display_name,
        selected_slice,
        selected_for_context,
    )
}

#[tauri::command]
pub fn attachment_detach_project(
    state: tauri::State<'_, AppState>,
    project_id: String,
    asset_id: String,
) -> AppResult<AssetReferenceImpact> {
    attachment_detach_project_impl(&state, &project_id, &asset_id)
}

fn attachment_detach_project_impl(
    state: &AppState,
    project_id: &str,
    asset_id: &str,
) -> AppResult<AssetReferenceImpact> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::detach_from_project(&conn, project_id, asset_id)
}

#[tauri::command]
pub fn attachment_reference_impact(
    state: tauri::State<'_, AppState>,
    asset_id: String,
) -> AppResult<AssetReferenceImpact> {
    attachment_reference_impact_impl(&state, &asset_id)
}

fn attachment_reference_impact_impl(
    state: &AppState,
    asset_id: &str,
) -> AppResult<AssetReferenceImpact> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::get_reference_impact(&conn, asset_id)
}

#[tauri::command]
pub fn attachment_delete_if_unreferenced(
    state: tauri::State<'_, AppState>,
    asset_id: String,
) -> AppResult<bool> {
    attachment_delete_if_unreferenced_impl(&state, &asset_id)
}

fn attachment_delete_if_unreferenced_impl(state: &AppState, asset_id: &str) -> AppResult<bool> {
    let rel_to_remove = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        asset::remove_row_if_unreferenced(&conn, asset_id)?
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
    attachment_render_pdf_page_image_impl(&state, &asset_id, page)
}

fn attachment_render_pdf_page_image_impl(
    state: &AppState,
    asset_id: &str,
    page: usize,
) -> AppResult<Vec<u8>> {
    let (record, rel_path) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        asset::get_with_path(&conn, asset_id)?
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
    attachment_build_citation_impl(
        &state,
        &asset_id,
        &locator,
        &snippet,
        &local_label,
        warnings.unwrap_or_default(),
    )
}

fn attachment_build_citation_impl(
    state: &AppState,
    asset_id: &str,
    locator: &AttachmentLocator,
    snippet: &str,
    local_label: &str,
    warnings: Vec<String>,
) -> AppResult<crate::attachments::budget::AssetCitation> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::build_attachment_citation(
        &conn,
        asset_id,
        locator,
        snippet,
        local_label,
        warnings,
    )
}

#[tauri::command]
pub fn attachment_list_conversation(
    state: tauri::State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ConversationAssetItem>> {
    attachment_list_conversation_impl(&state, &conversation_id)
}

fn attachment_list_conversation_impl(
    state: &AppState,
    conversation_id: &str,
) -> AppResult<Vec<ConversationAssetItem>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::list_authorized_for_conversation(&conn, conversation_id)
}

#[tauri::command]
pub fn attachment_revoke_conversation(
    state: tauri::State<'_, AppState>,
    conversation_id: String,
    asset_id: String,
) -> AppResult<bool> {
    attachment_revoke_conversation_impl(&state, &conversation_id, &asset_id)
}

fn attachment_revoke_conversation_impl(
    state: &AppState,
    conversation_id: &str,
    asset_id: &str,
) -> AppResult<bool> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))?;
    asset::revoke_for_conversation(&conn, conversation_id, asset_id)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::budget::AttachmentLocator;
    use crate::attachments::extract::parse_preview_sync;
    use crate::attachments::limits::MAX_BATCH_ITEMS;
    use crate::attachments::parse_image::ImageMeta;
    use crate::contract::{
        AssetKind as ContractAssetKind, AssetParseStatus, AuthMode, ErrorKind,
        InMemoryCredentialStore, MessageRole, MessageStatus, Protocol,
    };
    use crate::repo;

    fn state_with_dir(label: &str) -> (AppState, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-commands-attachment-{label}-{}",
            repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.data_dir = dir.clone();
        (state, dir)
    }

    fn encoded(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn bytes_item(name: &str, bytes: &[u8], confirmed: bool) -> AttachmentBytesInput {
        AttachmentBytesInput {
            original_name: name.to_owned(),
            base64_data: encoded(bytes),
            confirmed,
        }
    }

    fn sample_target() -> VisionTarget {
        VisionTarget {
            protocol: Protocol::OpenAiChat,
            auth_mode: AuthMode::ApiKey,
            preset_id: None,
            base_url: "https://example.invalid/v1".into(),
            remote_model_id: "test-model".into(),
            capability_vision: None,
        }
    }

    fn tiny_png() -> Vec<u8> {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut chunk = Vec::new();
        chunk.extend_from_slice(&13u32.to_be_bytes());
        chunk.extend_from_slice(b"IHDR");
        chunk.extend_from_slice(&1u32.to_be_bytes());
        chunk.extend_from_slice(&1u32.to_be_bytes());
        chunk.push(8);
        chunk.push(6);
        chunk.extend_from_slice(&[0, 0, 0]);
        let crc = crc32fast::hash(&chunk[4..]);
        chunk.extend_from_slice(&crc.to_be_bytes());
        png.extend_from_slice(&chunk);
        png
    }

    #[test]
    fn selector_mapping_and_parse_cancel_commands() {
        let sel = AssetSliceSelector::default();
        assert_eq!(
            map_selector_to_internal(SniffKind::Text, &sel, b"").unwrap(),
            SliceSelection::TextLines {
                start_line: 1,
                end_line: 200
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Markdown, &sel, b"").unwrap(),
            SliceSelection::TextLines {
                start_line: 1,
                end_line: 200
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Csv, &sel, b"").unwrap(),
            SliceSelection::CsvRange {
                row_start: 1,
                row_end: 50,
                col_start: 1,
                col_end: 20
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Pdf, &sel, b"").unwrap(),
            SliceSelection::PdfPages {
                page_start: 1,
                page_end: 5
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Docx, &sel, b"").unwrap(),
            SliceSelection::DocxParagraphs {
                para_start: 1,
                para_end: 40
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Xlsx, &sel, b"").unwrap(),
            SliceSelection::XlsxRange {
                sheet_index: 0,
                row_start: 1,
                row_end: 50,
                col_start: 1,
                col_end: 20
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Png, &sel, b"").unwrap(),
            SliceSelection::ImageFull { detail: None }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Jpeg, &sel, b"").unwrap(),
            SliceSelection::ImageFull { detail: None }
        );

        let custom = AssetSliceSelector {
            line_start: Some(0),
            line_end: Some(3),
            row_start: Some(2),
            row_end: Some(4),
            col_start: Some(1),
            col_end: Some(2),
            page_start: Some(2),
            page_end: Some(3),
            sheet_name: Some("missing".into()),
            include_as_image: false,
        };
        assert_eq!(
            map_selector_to_internal(SniffKind::Text, &custom, b"").unwrap(),
            SliceSelection::TextLines {
                start_line: 1,
                end_line: 3
            }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Csv, &custom, b"").unwrap(),
            SliceSelection::CsvRange {
                row_start: 2,
                row_end: 4,
                col_start: 1,
                col_end: 2
            }
        );
        assert!(map_selector_to_internal(SniffKind::Xlsx, &custom, b"not-xlsx").is_err());

        let as_image = AssetSliceSelector {
            include_as_image: true,
            ..Default::default()
        };
        assert_eq!(
            map_selector_to_internal(SniffKind::Png, &as_image, b"").unwrap(),
            SliceSelection::ImageFull { detail: None }
        );
        assert_eq!(
            map_selector_to_internal(SniffKind::Csv, &as_image, b"").unwrap_err().kind,
            ErrorKind::Invalid
        );

        let job = format!("parse-cancel-{}", repo::new_id());
        let token = PARSE_REGISTRY.register(&job);
        assert!(attachment_cancel_parse_impl(&job));
        assert!(token.is_cancelled());
        PARSE_REGISTRY.finish(&job);
        assert!(!attachment_cancel_parse_impl(&job));
    }

    #[tokio::test]
    async fn import_bytes_command_handles_valid_duplicates_and_rejections() {
        let (state, dir) = state_with_dir("import-bytes");
        let items = vec![
            bytes_item("notes.txt", b"alpha line one\nbeta line two\ngamma", true),
            bytes_item("table.csv", b"name,value\nalpha,1\nbeta,2\n", true),
            bytes_item("broken.txt", b"ignored", false),
            bytes_item("script.ps1", b"echo should-be-blocked", true),
        ];
        let mut items = items;
        items[2].base64_data = "!!!not-base64!!!".into();
        let result =
            attachment_import_bytes_impl(&state, items, Some("bytes-batch".into()))
                .await
                .unwrap();
        assert_eq!(result.assets.len(), 2);
        assert_eq!(result.rejected.len(), 2);
        let broken = result.rejected.iter().find(|r| r.name == "broken.txt").unwrap();
        assert!(broken.reason.contains("Base64"));
        let script = result.rejected.iter().find(|r| r.name == "script.ps1").unwrap();
        assert!(script.reason.contains("拒绝"));

        let txt = result
            .assets
            .iter()
            .find(|a| a.original_name == "notes.txt")
            .unwrap();
        assert_eq!(txt.kind, ContractAssetKind::Text);
        assert_eq!(txt.mime, "text/plain");
        assert_eq!(txt.parse_status, AssetParseStatus::Parsed);
        assert!(txt.confirmed);
        assert_eq!(txt.size_bytes, b"alpha line one\nbeta line two\ngamma".len() as u64);
        assert!(txt.meta.is_some());
        let (_, rel_path) = {
            let conn = state.db.lock().unwrap();
            asset::get_with_path(&conn, &txt.id).unwrap()
        };
        assert!(dir.join(&rel_path).is_file());

        // Re-importing identical bytes deduplicates by sha256.
        let duplicate = attachment_import_bytes_impl(
            &state,
            vec![bytes_item("renamed.txt", b"alpha line one\nbeta line two\ngamma", false)],
            None,
        )
        .await
        .unwrap();
        assert_eq!(duplicate.assets.len(), 1);
        assert_eq!(duplicate.assets[0].id, txt.id);

        // Oversized batch counts are rejected before touching storage.
        let too_many: Vec<_> = (0..=MAX_BATCH_ITEMS)
            .map(|idx| bytes_item(&format!("f{idx}.txt"), b"x", false))
            .collect();
        assert_eq!(
            attachment_import_bytes_impl(&state, too_many, None)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        // All-invalid-base64 batch returns empty assets and rejection reasons.
        let invalid_only = attachment_import_bytes_impl(
            &state,
            vec![AttachmentBytesInput {
                original_name: "bad.txt".into(),
                base64_data: "@@@".into(),
                confirmed: false,
            }],
            None,
        )
        .await
        .unwrap();
        assert!(invalid_only.assets.is_empty());
        assert_eq!(invalid_only.rejected.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn import_paths_command_reads_files_and_reports_rejections() {
        let (state, dir) = state_with_dir("import-paths");
        let inputs = dir.join("inputs");
        std::fs::create_dir_all(&inputs).unwrap();
        let notes = inputs.join("notes.txt");
        std::fs::write(&notes, b"hello from disk").unwrap();
        let blocked = inputs.join("blocked.ps1");
        std::fs::write(&blocked, b"Write-Host nope").unwrap();
        let empty = inputs.join("empty.txt");
        std::fs::write(&empty, b"").unwrap();
        let missing = inputs.join("missing.txt");

        let paths = vec![
            notes.to_string_lossy().into_owned(),
            blocked.to_string_lossy().into_owned(),
            empty.to_string_lossy().into_owned(),
            missing.to_string_lossy().into_owned(),
        ];
        let result = attachment_import_impl(&state, paths, Some("paths-batch".into()), Some(true))
            .await
            .unwrap();
        assert_eq!(result.assets.len(), 1);
        assert_eq!(result.assets[0].original_name, "notes.txt");
        assert!(result.assets[0].confirmed);
        assert_eq!(result.rejected.len(), 3);
        assert!(result.rejected.iter().any(|r| r.name == "blocked.ps1"));
        assert!(result.rejected.iter().any(|r| r.name == "empty.txt"));
        assert!(result.rejected.iter().any(|r| r.name == "missing.txt"));

        let too_many: Vec<String> = (0..=MAX_BATCH_ITEMS)
            .map(|idx| format!("missing-{idx}.txt"))
            .collect();
        assert_eq!(
            attachment_import_impl(&state, too_many, None, None)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn preview_slice_and_send_preview_commands() {
        let (state, dir) = state_with_dir("preview-slice");
        let imported = attachment_import_bytes_impl(
            &state,
            vec![
                bytes_item("table.csv", b"name,value\nalpha,1\nbeta,2\n", true),
                bytes_item("notes.txt", b"line one\nline two\nline three", true),
                bytes_item("pixel.png", &tiny_png(), true),
            ],
            Some("preview-batch".into()),
        )
        .await
        .unwrap();
        assert_eq!(imported.assets.len(), 3);
        let csv = imported.assets.iter().find(|a| a.original_name == "table.csv").unwrap();
        let txt = imported.assets.iter().find(|a| a.original_name == "notes.txt").unwrap();
        let png = imported.assets.iter().find(|a| a.original_name == "pixel.png").unwrap();
        assert_eq!(png.kind, ContractAssetKind::Image);
        assert_eq!(txt.kind, ContractAssetKind::Text);

        let preview = attachment_preview_impl(&state, &csv.id).await.unwrap();
        assert_eq!(preview.asset.id, csv.id);
        assert!(preview.text_preview.as_deref().unwrap().contains("alpha"));
        assert_eq!(preview.row_count, Some(3));
        assert_eq!(preview.col_count, Some(2));
        assert!(preview.warnings.is_empty());

        let txt_preview = attachment_preview_impl(&state, &txt.id).await.unwrap();
        assert_eq!(txt_preview.row_count, Some(3));
        assert!(txt_preview.text_preview.as_deref().unwrap().contains("line two"));

        let png_preview = attachment_preview_impl(&state, &png.id).await.unwrap();
        assert_eq!(png_preview.width, Some(1));
        assert_eq!(png_preview.height, Some(1));
        assert!(png_preview
            .image_data_url
            .as_deref()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        assert_eq!(
            attachment_preview_impl(&state, "missing-asset").await.unwrap_err().kind,
            ErrorKind::NotFound
        );

        let selector = AssetSliceSelector {
            row_start: Some(1),
            row_end: Some(2),
            col_start: Some(1),
            col_end: Some(1),
            ..Default::default()
        };
        let slice = attachment_extract_slice_impl(&state, csv.id.clone(), selector.clone())
            .await
            .unwrap();
        assert_eq!(slice.asset_id, csv.id);
        assert_eq!(slice.slice, selector);
        let text = slice.text.unwrap();
        assert!(!text.is_empty());
        assert_eq!(slice.byte_size, text.len());
        assert!(slice.estimated_tokens > 0);
        assert!(slice.locator.is_object());

        let text_slice = attachment_extract_slice_impl(
            &state,
            txt.id.clone(),
            AssetSliceSelector {
                line_start: Some(1),
                line_end: Some(2),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(text_slice.text.unwrap().contains("line one"));

        let send_preview = attachment_build_send_preview_impl(
            &state,
            sample_target(),
            vec![
                SendPreviewSliceInput {
                    asset_id: txt.id.clone(),
                    slice: AssetSliceSelector {
                        line_start: Some(1),
                        line_end: Some(2),
                        ..Default::default()
                    },
                },
                SendPreviewSliceInput {
                    asset_id: csv.id.clone(),
                    slice: AssetSliceSelector {
                        row_start: Some(1),
                        row_end: Some(2),
                        ..Default::default()
                    },
                },
            ],
            Some(10_000),
        )
        .await
        .unwrap();
        assert_eq!(send_preview.model_id, "test-model");
        assert_eq!(send_preview.slices.len(), 2);
        assert!(send_preview.total_bytes > 0);
        assert!(!send_preview.over_budget);
        assert!(send_preview.blocked_reason.is_none());
        assert!(send_preview.budget_limit_tokens > 0);

        let over = attachment_build_send_preview_impl(
            &state,
            sample_target(),
            vec![SendPreviewSliceInput {
                asset_id: txt.id.clone(),
                slice: AssetSliceSelector::default(),
            }],
            Some(1),
        )
        .await
        .unwrap();
        assert!(over.over_budget);
        assert!(over.blocked_reason.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarize_preview_handles_image_inline_and_oversize_warnings() {
        let record = AssetRecord {
            id: "asset-1".into(),
            sha256: "abc".into(),
            original_name: "pixel.png".into(),
            kind: ContractAssetKind::Image,
            mime: "image/png".into(),
            size_bytes: 10,
            parse_status: AssetParseStatus::Parsed,
            parse_error: None,
            meta: None,
            ref_count: 0,
            confirmed: true,
            created_at: 1,
            updated_at: 1,
        };
        let internal = InternalPreview::Image {
            meta: ImageMeta {
                width: 12,
                height: 34,
                mime: "image/png".into(),
                size_bytes: 10,
                has_alpha: Some(true),
            },
        };
        let small = summarize_preview(record.clone(), &internal, Some(b"abc"));
        assert_eq!(small.width, Some(12));
        assert_eq!(small.height, Some(34));
        assert_eq!(
            small.image_data_url.as_deref(),
            Some("data:image/png;base64,YWJj")
        );
        assert!(small.warnings.is_empty());

        let large_bytes = vec![0u8; 2 * 1024 * 1024 + 1];
        let large = summarize_preview(record.clone(), &internal, Some(&large_bytes));
        assert!(large.image_data_url.is_none());
        assert_eq!(large.warnings.len(), 1);
        assert!(large.warnings[0].contains("2 MiB"));

        let no_bytes = summarize_preview(record, &internal, None);
        assert!(no_bytes.image_data_url.is_none());
        assert!(no_bytes.warnings.is_empty());
    }

    #[tokio::test]
    async fn project_and_conversation_asset_commands() {
        let (state, dir) = state_with_dir("project-conversation");
        let imported = attachment_import_bytes_impl(
            &state,
            vec![
                bytes_item("one.txt", b"one content", true),
                bytes_item("two.txt", b"two content", true),
            ],
            Some("bindings".into()),
        )
        .await
        .unwrap();
        let one = imported.assets[0].clone();
        let two = imported.assets[1].clone();
        let (_, one_rel) = {
            let conn = state.db.lock().unwrap();
            asset::get_with_path(&conn, &one.id).unwrap()
        };

        let (project, conv, msg) = {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "资料项目", None, None).unwrap();
            let conv = repo::conversation::create(&conn, "资料会话").unwrap();
            crate::projects::repo::move_conversation(&conn, &conv.id, Some(&project.id)).unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                "see attachment",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            (project, conv, msg)
        };

        let selector = AssetSliceSelector {
            line_start: Some(1),
            line_end: Some(1),
            ..Default::default()
        };
        let binding = attachment_attach_project_impl(
            &state,
            &project.id,
            &one.id,
            Some("别名"),
            Some(&selector),
            true,
        )
        .unwrap();
        assert_eq!(binding.display_name, "别名");
        let listed = attachment_list_project_impl(&state, &project.id).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].selected_for_context);
        assert_eq!(listed[0].selected_slice, Some(selector.clone()));

        let impact = attachment_reference_impact_impl(&state, &one.id).unwrap();
        assert_eq!(impact.project_ref_count, 1);
        assert_eq!(impact.total_refs, 1);
        assert!(!impact.can_delete_file);
        assert!(!attachment_delete_if_unreferenced_impl(&state, &one.id).unwrap());

        let detach = attachment_detach_project_impl(&state, &project.id, &one.id).unwrap();
        assert_eq!(detach.project_ref_count, 0);
        assert_eq!(detach.total_refs, 0);
        assert!(detach.can_delete_file);

        let citation = attachment_build_citation_impl(
            &state,
            &one.id,
            &AttachmentLocator {
                kind: "text".into(),
                page_start: None,
                page_end: None,
                sheet_index: None,
                sheet_name: None,
                row_start: None,
                row_end: None,
                col_start: None,
                col_end: None,
                line_start: Some(1),
                line_end: Some(1),
                para_start: None,
                para_end: None,
                width: None,
                height: None,
            },
            &"x".repeat(700),
            "A1",
            vec!["warn".into()],
        )
        .unwrap();
        assert_eq!(citation.asset_id, one.id);
        assert_eq!(citation.local_label, "A1");
        assert_eq!(citation.source_kind, "attachmentPage");
        assert_eq!(citation.warnings, vec!["warn".to_owned()]);
        assert!(citation.snippet.ends_with('…'));
        assert_eq!(
            attachment_build_citation_impl(
                &state,
                "missing-asset",
                &AttachmentLocator {
                    kind: "text".into(),
                    page_start: None,
                    page_end: None,
                    sheet_index: None,
                    sheet_name: None,
                    row_start: None,
                    row_end: None,
                    col_start: None,
                    col_end: None,
                    line_start: None,
                    line_end: None,
                    para_start: None,
                    para_end: None,
                    width: None,
                    height: None,
                },
                "snippet",
                "A1",
                vec![],
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        assert!(attachment_delete_if_unreferenced_impl(&state, &one.id).unwrap());
        let gone = {
            let conn = state.db.lock().unwrap();
            asset::get(&conn, &one.id).unwrap_err()
        };
        assert_eq!(gone.kind, ErrorKind::NotFound);
        // The private blob is removed when the unreferenced row is deleted.
        let deleted = state.data_dir.join(&one_rel);
        assert!(!deleted.exists());

        // Message bindings authorize conversation listing and explicit revocation.
        {
            let conn = state.db.lock().unwrap();
            asset::attach_to_message(&conn, &msg.id, &two.id, Some("A1"), None, true).unwrap();
        }
        let authorized = attachment_list_conversation_impl(&state, &conv.id).unwrap();
        assert_eq!(authorized.len(), 1);
        assert_eq!(authorized[0].asset.id, two.id);
        assert_eq!(authorized[0].source, "conversation");
        assert!(attachment_revoke_conversation_impl(&state, &conv.id, &two.id).unwrap());
        assert!(attachment_list_conversation_impl(&state, &conv.id).unwrap().is_empty());
        assert!(!attachment_revoke_conversation_impl(&state, &conv.id, &two.id).unwrap());

        // Non-PDF render path surfaces the parser error, while missing assets are NotFound.
        assert!(attachment_render_pdf_page_image_impl(&state, &two.id, 1).is_err());
        assert_eq!(
            attachment_render_pdf_page_image_impl(&state, "missing-asset", 1)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarize_preview_text_csv_and_other_variants() {
        let record = AssetRecord {
            id: "asset-2".into(),
            sha256: "def".into(),
            original_name: "sample.csv".into(),
            kind: ContractAssetKind::Csv,
            mime: "text/csv".into(),
            size_bytes: 20,
            parse_status: AssetParseStatus::Parsed,
            parse_error: None,
            meta: None,
            ref_count: 0,
            confirmed: true,
            created_at: 1,
            updated_at: 1,
        };

        let csv_preview =
            parse_preview_sync(b"name,value\nalpha,1\n", SniffKind::Csv, "sample.csv", None)
                .unwrap();
        let csv = summarize_preview(record.clone(), &csv_preview, None);
        assert!(csv.text_preview.as_deref().unwrap().contains("name, value"));
        assert_eq!(csv.row_count, Some(2));
        assert_eq!(csv.col_count, Some(2));

        let text_preview =
            parse_preview_sync(b"# Title\nbody\n", SniffKind::Markdown, "doc.md", None).unwrap();
        let text = summarize_preview(record, &text_preview, None);
        assert!(text.text_preview.as_deref().unwrap().contains("# Title"));
        assert_eq!(text.row_count, Some(3));
    }

    #[test]
    fn summarize_preview_pdf_xlsx_and_docx_variants() {
        let record = AssetRecord {
            id: "asset-doc".into(),
            sha256: "def".into(),
            original_name: "sample.pdf".into(),
            kind: ContractAssetKind::Pdf,
            mime: "application/pdf".into(),
            size_bytes: 20,
            parse_status: AssetParseStatus::Parsed,
            parse_error: None,
            meta: None,
            ref_count: 0,
            confirmed: true,
            created_at: 1,
            updated_at: 1,
        };

        let pdf_preview = InternalPreview::Pdf {
            preview: parse_pdf::PdfPreview {
                status: parse_pdf::PdfParseStatus::Ok,
                page_count: 2,
                total_chars: 10,
                can_render_page_images: false,
                pages: vec![parse_pdf::PdfPageInfo {
                    page: 1,
                    char_count: 5,
                    has_images: false,
                    sample_text: "hello".into(),
                }],
                message: Some("pdf note".into()),
                warnings: vec!["warn".into()],
            },
        };
        let pdf = summarize_preview(record.clone(), &pdf_preview, None);
        assert_eq!(pdf.page_count, Some(2));
        assert!(pdf.text_preview.unwrap().contains("[第 1 页] hello"));
        assert!(pdf.warnings.iter().any(|w| w == "pdf note"));

        let xlsx_preview = InternalPreview::Xlsx {
            preview: crate::attachments::parse_xlsx::XlsxPreview {
                sheets: vec![
                    crate::attachments::parse_xlsx::XlsxSheetMeta {
                        index: 0,
                        name: "Sheet1".into(),
                        row_count: 2,
                        col_count: 2,
                        has_formulas: false,
                        sample_rows: vec![vec!["a".into(), "b".into()]],
                    },
                    crate::attachments::parse_xlsx::XlsxSheetMeta {
                        index: 1,
                        name: "Empty".into(),
                        row_count: 1,
                        col_count: 1,
                        has_formulas: false,
                        sample_rows: vec![],
                    },
                ],
                total_cells: 3,
                formula_cell_count: 0,
                warnings: vec![],
            },
        };
        let xlsx = summarize_preview(record.clone(), &xlsx_preview, None);
        assert_eq!(xlsx.sheet_names.len(), 2);
        assert_eq!(xlsx.row_count, Some(2));
        assert_eq!(xlsx.col_count, Some(2));
        let xlsx_text = xlsx.text_preview.unwrap();
        assert!(xlsx_text.contains("Sheet1"));
        assert!(xlsx_text.contains("a | b"));
        assert!(xlsx_text.contains("Empty"));

        let xlsx_single = InternalPreview::Xlsx {
            preview: crate::attachments::parse_xlsx::XlsxPreview {
                sheets: vec![crate::attachments::parse_xlsx::XlsxSheetMeta {
                    index: 0,
                    name: "Only".into(),
                    row_count: 1,
                    col_count: 1,
                    has_formulas: false,
                    sample_rows: vec![vec!["x".into()]],
                }],
                total_cells: 1,
                formula_cell_count: 0,
                warnings: vec![],
            },
        };
        assert_eq!(
            summarize_preview(record.clone(), &xlsx_single, None)
                .text_preview
                .as_deref(),
            Some("x")
        );
        let xlsx_empty = InternalPreview::Xlsx {
            preview: crate::attachments::parse_xlsx::XlsxPreview {
                sheets: vec![],
                total_cells: 0,
                formula_cell_count: 0,
                warnings: vec![],
            },
        };
        assert!(summarize_preview(record.clone(), &xlsx_empty, None)
            .text_preview
            .is_none());

        let docx_preview = InternalPreview::Docx {
            preview: crate::attachments::parse_docx::DocxPreview {
                total_paragraphs: 2,
                total_chars: 10,
                table_count: 0,
                headings: vec![],
                sample_paragraphs: vec![
                    crate::attachments::parse_docx::DocxParagraph {
                        index: 1,
                        heading_level: Some(1),
                        text: "Title".into(),
                    },
                    crate::attachments::parse_docx::DocxParagraph {
                        index: 2,
                        heading_level: None,
                        text: "Body".into(),
                    },
                ],
                warnings: vec!["docwarn".into()],
            },
        };
        let docx = summarize_preview(record, &docx_preview, None);
        assert_eq!(docx.row_count, Some(2));
        assert!(docx.text_preview.unwrap().contains("Title\n\nBody"));
        assert_eq!(docx.warnings, vec!["docwarn".to_string()]);
    }

    #[tokio::test]
    async fn import_corrupted_pdf_cleans_up_stored_object() {
        let (state, dir) = state_with_dir("import-bad-pdf");
        let result = attachment_import_bytes_impl(
            &state,
            vec![bytes_item("broken.pdf", b"%PDF-1.4 not-a-real-pdf", true)],
            Some("bad-pdf".into()),
        )
        .await
        .unwrap();
        assert!(result.assets.is_empty());
        assert_eq!(result.rejected.len(), 1);
        assert_eq!(result.rejected[0].name, "broken.pdf");
        let conn = state.db.lock().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
        drop(conn);
        // No stored object files remain after the failed parse cleanup.
        let mut stack = vec![dir.clone()];
        let mut files = 0usize;
        while let Some(path) = stack.pop() {
            if let Ok(entries) = std::fs::read_dir(&path) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else {
                        files += 1;
                    }
                }
            }
        }
        assert_eq!(files, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn ensure_send_allowed_blocks_budget_violations() {
        let target = sample_target();
        let empty = build_send_preview(&target, vec![], Some(10));
        assert!(ensure_send_allowed(&empty).is_ok());

        let item = SendPreviewItem {
            asset_id: "asset".into(),
            original_name: "notes.txt".into(),
            kind: SniffKind::Text,
            sha256: "abc".into(),
            is_image: false,
            locator: AttachmentLocator {
                kind: "text".into(),
                page_start: None,
                page_end: None,
                sheet_index: None,
                sheet_name: None,
                row_start: None,
                row_end: None,
                col_start: None,
                col_end: None,
                line_start: Some(1),
                line_end: Some(1),
                para_start: None,
                para_end: None,
                width: None,
                height: None,
            },
            text_content: Some("content".into()),
            char_count: 100,
            estimated_tokens: 67,
            image_bytes: 0,
            warnings: vec![],
        };
        let blocked = build_send_preview(&target, vec![item], Some(10));
        assert!(blocked.over_budget);
        assert_eq!(ensure_send_allowed(&blocked).unwrap_err().kind, ErrorKind::Invalid);
    }
}
