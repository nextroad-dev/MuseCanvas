//! Artifact CRUD, targeted edit proposal, version comparison, and export commands.
//! Versions remain immutable; edits and proposals enforce conversation scope and base-version checks.

use super::conversation::lock_db;
use crate::citations;
use crate::contract::{
    AppError, AppResult, ArtifactDiff, ArtifactDocument, ArtifactEditProposal,
    ArtifactEditProposalCreateInput, ArtifactEditTarget, ArtifactExportInput,
    ArtifactExportMode, ArtifactExportPathSelection, ArtifactExportPreview, ArtifactExportResult,
    ArtifactExportSourcesFormat, ArtifactMultiCompareResult, ArtifactSummary,
    ArtifactTargetResolved, ArtifactType, ArtifactVersion, OfflineZipManifest,
};
use crate::export::{
    self,
    format::SourceAttributionEntry,
    ExportMode, ExportRequest,
};
use crate::repo;
use crate::AppState;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub fn artifact_list(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ArtifactSummary>> {
    repo::artifact::list(&*lock_db(&state)?, &conversation_id)
}

#[tauri::command]
pub fn artifact_read(
    state: State<'_, AppState>,
    artifact_id: String,
    version_id: Option<String>,
) -> AppResult<ArtifactDocument> {
    repo::artifact::read(
        &*lock_db(&state)?,
        &state.data_dir,
        &artifact_id,
        version_id.as_deref(),
    )
}

#[tauri::command]
pub fn artifact_history(
    state: State<'_, AppState>,
    artifact_id: String,
) -> AppResult<Vec<ArtifactVersion>> {
    repo::artifact::history(&*lock_db(&state)?, &artifact_id)
}

/// Creates a user-originated artifact.
#[tauri::command]
pub fn artifact_create(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_type: ArtifactType,
    title: String,
    content: String,
    language: Option<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::create(
        &conn,
        &state.data_dir,
        &conversation_id,
        artifact_type,
        &title,
        &content,
        language.as_deref(),
        "user",
        None,
        None,
        None,
        None,
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    Ok(doc)
}

pub(crate) fn artifact_update_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    artifact_id: &str,
    base_version_id: &str,
    content: &str,
    title: Option<&str>,
    change_summary: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files = Vec::new();
    let result = (|| -> AppResult<ArtifactDocument> {
        let doc = repo::artifact::update_with_options_in_tx(
            &tx,
            data_dir,
            artifact_id,
            base_version_id,
            content,
            title,
            "user",
            change_summary,
            None,
            None,
            None,
            None,
            None,
            &mut created_files,
        )?;
        // E04: any chart/sheet rewrite through the generic update path marks dependent bindings stale
        // inside the same SQLite transaction.
        if doc.version_id != base_version_id {
            super::sheet::mark_chart_bindings_stale(&tx, &doc.id)?;
        }
        Ok(doc)
    })();
    match result {
        Ok(doc) => {
            tx.commit()?;
            Ok(doc)
        }
        Err(err) => {
            drop(tx);
            for path in &created_files {
                let _ = std::fs::remove_file(path);
            }
            Err(err)
        }
    }
}

#[tauri::command]
pub fn artifact_update(
    state: State<'_, AppState>,
    artifact_id: String,
    base_version_id: String,
    content: String,
    title: Option<String>,
    change_summary: Option<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = artifact_update_inner(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &content,
        title.as_deref(),
        change_summary.as_deref(),
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    Ok(doc)
}

pub(crate) fn artifact_revert_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    artifact_id: &str,
    base_version_id: &str,
    target_version_id: &str,
) -> AppResult<ArtifactDocument> {
    let owner: String = conn.query_row(
        "SELECT conversation_id FROM artifacts WHERE id = ?1",
        [artifact_id],
        |row| row.get(0),
    )?;
    repo::artifact::revert_with_hook(
        conn,
        data_dir,
        &owner,
        artifact_id,
        base_version_id,
        target_version_id,
        |tx, art_id, from_ver, to_ver, content| {
            citations::binding::restore_version_bindings(tx, art_id, from_ver, to_ver)?;
            citations::binding::revalidate_version_bindings(tx, art_id, to_ver, content)?;
            super::sheet::mark_chart_bindings_stale(tx, art_id)?;
            Ok(())
        },
    )
}

#[tauri::command]
pub fn artifact_revert(
    state: State<'_, AppState>,
    artifact_id: String,
    base_version_id: String,
    target_version_id: String,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = artifact_revert_inner(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &target_version_id,
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    Ok(doc)
}

#[tauri::command]
pub fn artifact_diff(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    from_version_id: String,
    to_version_id: String,
) -> AppResult<ArtifactDiff> {
    repo::artifact::diff_versions_contract(
        &*lock_db(&state)?,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &from_version_id,
        &to_version_id,
    )
}

#[tauri::command]
pub fn artifact_locate_target(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: String,
    target: ArtifactEditTarget,
) -> AppResult<ArtifactTargetResolved> {
    repo::artifact::locate_target_contract(
        &*lock_db(&state)?,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &version_id,
        &target,
    )
}

#[tauri::command]
pub fn artifact_proposal_list(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: Option<String>,
) -> AppResult<Vec<ArtifactEditProposal>> {
    repo::artifact::proposal_list(
        &*lock_db(&state)?,
        &conversation_id,
        artifact_id.as_deref(),
    )
}

#[tauri::command]
pub fn artifact_proposal_create(
    state: State<'_, AppState>,
    input: ArtifactEditProposalCreateInput,
) -> AppResult<ArtifactEditProposal> {
    repo::artifact::proposal_create(&*lock_db(&state)?, &state.data_dir, &input)
}

pub(crate) fn artifact_proposal_apply_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    proposal_id: &str,
) -> AppResult<(ArtifactDocument, bool)> {
    let (doc, _proposal, is_noop) = repo::artifact::proposal_apply_with_hook(
        conn,
        data_dir,
        conversation_id,
        proposal_id,
        |tx, art_id, from_ver, to_ver, new_content| {
            citations::binding::copy_bindings_to_version(tx, art_id, from_ver, to_ver, None)?;
            citations::binding::revalidate_version_bindings(tx, art_id, to_ver, new_content)?;
            super::sheet::mark_chart_bindings_stale(tx, art_id)?;
            Ok(())
        },
    )?;
    Ok((doc, is_noop))
}

#[tauri::command]
pub fn artifact_proposal_apply(
    state: State<'_, AppState>,
    conversation_id: String,
    proposal_id: String,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let (doc, is_noop) =
        artifact_proposal_apply_inner(&conn, &state.data_dir, &conversation_id, &proposal_id)?;
    if !is_noop {
        let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    }
    Ok(doc)
}

#[tauri::command]
pub fn artifact_proposal_reject(
    state: State<'_, AppState>,
    conversation_id: String,
    proposal_id: String,
) -> AppResult<ArtifactEditProposal> {
    repo::artifact::proposal_reject(&*lock_db(&state)?, &conversation_id, &proposal_id)
}

#[tauri::command]
pub fn artifact_set_version_meta(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: String,
    label: Option<String>,
    clear_label: Option<bool>,
    milestone: Option<bool>,
) -> AppResult<ArtifactVersion> {
    let label_patch = if clear_label == Some(true) {
        Some(None)
    } else {
        label.as_deref().map(Some)
    };
    repo::artifact::set_version_meta(
        &*lock_db(&state)?,
        &conversation_id,
        &artifact_id,
        &version_id,
        label_patch,
        milestone,
    )
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn artifact_branch(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    from_version_id: String,
    branch_label: Option<String>,
    content: String,
    title: Option<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::create_branch(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &from_version_id,
        branch_label.as_deref(),
        &content,
        title.as_deref(),
        "user",
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    Ok(doc)
}

#[tauri::command]
pub fn artifact_compare_multi(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    compare_ids: Vec<String>,
) -> AppResult<ArtifactMultiCompareResult> {
    repo::artifact::compare_multi(
        &*lock_db(&state)?,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &base_version_id,
        &compare_ids,
    )
}

#[tauri::command]
pub fn artifact_export_preview(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: Option<String>,
    mode: ArtifactExportMode,
    page_breaks: Option<Vec<u32>>,
    known_local_paths: Option<Vec<String>>,
    pdf_html: Option<String>,
) -> AppResult<ArtifactExportPreview> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        version_id.as_deref(),
    )?;
    if doc.r#type == ArtifactType::WebApp {
        return Err(AppError::invalid("网页产物请使用专用的可运行站点 ZIP 导出"));
    }
    let print_payload = pdf_html.as_deref().filter(|html| !html.trim().is_empty());
    if mode == ArtifactExportMode::Pdf && print_payload.is_none() {
        return Err(AppError::invalid(
            "PDF 导出预览缺少待打印的页面内容（pdfHtml），无法生成绑定打印内容的预览摘要",
        ));
    }
    Ok(export::inspect_export_preview_with_print_payload(
        &doc,
        mode,
        page_breaks.as_deref().unwrap_or(&[]),
        known_local_paths.as_deref().unwrap_or(&[]),
        print_payload,
    ))
}

#[tauri::command]
pub fn artifact_export_zip(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: Option<String>,
    target_path: String,
    allow_overwrite: Option<bool>,
    local_assets: Option<Vec<(String, String)>>,
) -> AppResult<OfflineZipManifest> {
    let (doc, auto_assets) = {
        let conn = lock_db(&state)?;
        let doc = repo::artifact::read_scoped(
            &conn,
            &state.data_dir,
            &conversation_id,
            &artifact_id,
            version_id.as_deref(),
        )?;
        if doc.r#type == ArtifactType::WebApp {
            return Err(AppError::invalid("网页产物不能作为安全静态副本导出，请使用可运行站点 ZIP"));
        }
        let mut resolved: Vec<(String, Vec<u8>)> = Vec::new();
        if local_assets.as_ref().map(|v| v.is_empty()).unwrap_or(true) {
            if let Ok(conv) = repo::conversation::get(&conn, &conversation_id) {
                if let Some(pid) = conv.project_id.as_deref() {
                    if let Ok(bindings) = repo::asset::list_for_project(&conn, pid) {
                        for b in bindings {
                            if !b.asset.confirmed {
                                continue;
                            }
                            let name = if b.display_name.trim().is_empty() {
                                b.asset.original_name.clone()
                            } else {
                                b.display_name.clone()
                            };
                            let candidates = [
                                name.clone(),
                                format!("assets/{name}"),
                                b.asset.original_name.clone(),
                                format!("assets/{}", b.asset.original_name),
                            ];
                            if let Some(matched_ref) = candidates.into_iter().find(|c| !c.is_empty() && doc.content.contains(c.as_str())) {
                                if let Ok((rec, rel)) = repo::asset::get_with_path(&conn, &b.asset.id) {
                                    if let Ok(bytes) = crate::attachments::store::read_object_bytes(&state.data_dir, &rel, &rec.sha256) {
                                        resolved.push((matched_ref, bytes));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        (doc, resolved)
    };
    let mut decoded_assets: Vec<(String, Vec<u8>)> = auto_assets;
    for (rel_path, b64) in local_assets.unwrap_or_default() {
        let raw = BASE64_STANDARD
            .decode(b64.trim())
            .map_err(|_| AppError::invalid(format!("资源 {rel_path} 的 base64 数据无效")))?;
        decoded_assets.push((rel_path, raw));
    }
    export::safe_static::package_offline_zip(
        &doc,
        &target_path,
        &decoded_assets,
        allow_overwrite.unwrap_or(false),
    )
}

fn sanitize_export_extension(raw: Option<&str>) -> String {
    let candidate = raw
        .unwrap_or("")
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if !candidate.is_empty()
        && candidate.len() <= 12
        && candidate.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        candidate
    } else {
        "txt".to_owned()
    }
}

/// Sanitizes an optional default filename and extension passed to the native Save dialog.
/// Falls back to `artifact.<ext>` on empty or unsafe inputs.
pub fn sanitize_default_export_file_name(raw: Option<&str>, extension: Option<&str>) -> String {
    let safe_ext = sanitize_export_extension(extension);
    let fallback = format!("artifact.{safe_ext}");
    let Some(candidate) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback;
    };
    if candidate.contains('/')
        || candidate.contains('\\')
        || candidate.contains("..")
        || candidate.contains('\0')
    {
        return fallback;
    }
    let suffix = format!(".{safe_ext}");
    let with_ext = if candidate.to_ascii_lowercase().ends_with(&suffix) {
        candidate.to_owned()
    } else {
        format!("{candidate}.{safe_ext}")
    };
    if crate::export::path_guard::validate_file_name(&with_ext).is_err() {
        return fallback;
    }
    with_ext
}

/// Opens the OS native Save dialog for exporting an artifact.
/// Returns `Ok(None)` when cancelled by the user.
#[tauri::command]
pub async fn artifact_pick_export_path(
    app: AppHandle,
    window: WebviewWindow,
    default_file_name: Option<String>,
    extension: Option<String>,
) -> AppResult<Option<ArtifactExportPathSelection>> {
    let safe_ext = sanitize_export_extension(extension.as_deref());
    let safe_name = sanitize_default_export_file_name(
        default_file_name.as_deref(),
        Some(safe_ext.as_str()),
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_parent(&window)
        .set_title("导出作品")
        .set_file_name(&safe_name)
        .add_filter("导出文件", &[safe_ext.as_str()])
        .save_file(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = rx
        .await
        .map_err(|_| AppError::internal("系统文件选择器当前不可用"))?;
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::invalid(format!("无法读取所选路径：{e}")))?;
    let path_str = path_buf
        .to_str()
        .ok_or_else(|| AppError::invalid("所选路径包含无法识别的字符"))?
        .to_owned();
    // Windows IFileSaveDialog and macOS NSSavePanel only return an existing path
    // after the user explicitly confirms replacing it in the native dialog.
    let overwrite_confirmed = std::fs::symlink_metadata(&path_buf).is_ok();
    Ok(Some(ArtifactExportPathSelection {
        path: path_str,
        overwrite_confirmed,
    }))
}

#[tauri::command]
pub fn artifact_export(
    state: State<'_, AppState>,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let (doc, sources, bound_views) = {
        let conn = lock_db(&state)?;
        let mut doc = repo::artifact::read_scoped(
            &conn,
            &state.data_dir,
            &input.conversation_id,
            &input.artifact_id,
            input.version_id.as_deref(),
        )?;
        if doc.r#type==ArtifactType::Composition {
            let mut v:serde_json::Value=serde_json::from_str(&crate::artifact_spec::composer::visible(&doc.content)?)?;
            if v["schemaVersion"]==2 {
                if let Some(pool)=v["components"].as_object_mut(){
                    for (id,c) in pool{
                        if c["type"]!="Chat"{continue}
                        let rows=repo::component_chat::history_at(&conn,&doc.id,id,Some(&doc.version_id))?;
                        let mut messages=Vec::new();
                        for row in rows.as_array().into_iter().flatten(){
                            messages.push(serde_json::json!({"role":"user","text":row["question"]}));
                            messages.push(serde_json::json!({"role":"assistant","text":row["answer"]}));
                        }
                        if messages.is_empty(){
                            c["type"]="Text".into();
                            c["props"]=serde_json::json!({"text":c["props"]["title"]});
                        }else{
                            c["type"]="ChatSnapshot".into();
                            c["props"]=serde_json::json!({"messages":messages});
                        }
                    }
                }
                doc.content=v.to_string();
            }
        }
        let sources = repo::artifact::load_version_sources(&conn, &doc.id, &doc.version_id)?;
        let bound_views = citations::binding::list_version_sources(&conn, &doc.id, &doc.version_id)?;
        (doc, sources, bound_views)
    };
    execute_export_with_bindings(&doc, &sources, &bound_views, &input)
}

#[tauri::command]
pub fn artifact_export_png(
    state: State<'_, AppState>,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let mut png_input = input;
    png_input.mode = ArtifactExportMode::Png;
    artifact_export(state, png_input)
}

#[tauri::command]
pub async fn artifact_export_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let include_sources_markdown = matches!(input.sources_format, ArtifactExportSourcesFormat::Markdown);
    let include_sources_json = matches!(input.sources_format, ArtifactExportSourcesFormat::Json);

    let (doc, sources, bound_views) = {
        let conn = lock_db(&state)?;
        let doc = repo::artifact::read_scoped(
            &conn,
            &state.data_dir,
            &input.conversation_id,
            &input.artifact_id,
            input.version_id.as_deref(),
        )?;
        if !matches!(
            doc.r#type,
            ArtifactType::Composition | ArtifactType::Slides | ArtifactType::Html | ArtifactType::Markdown
        ) {
            return Err(AppError::invalid("PDF 导出仅适用于组合页面、演示文稿、HTML 或 Markdown 作品"));
        }
        let sources = repo::artifact::load_version_sources(&conn, &doc.id, &doc.version_id)?;
        let bound_views = citations::binding::list_version_sources(&conn, &doc.id, &doc.version_id)?;
        (doc, sources, bound_views)
    };

    validate_pdf_export_preview(&doc, &input)?;

    // Validate destination and sidecar paths before spinning up the offscreen WebView.
    export::preflight_export_paths(
        &input.target_path,
        input.allow_overwrite,
        include_sources_markdown,
        include_sources_json,
    )?;

    let raw_html = input
        .pdf_html
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AppError::invalid("PDF 导出缺少待打印的页面内容"))?;

    let pdf_bytes = export::pdf::render_html_to_pdf_bytes(&app, raw_html).await?;

    let manifest_value = if !bound_views.is_empty() {
        Some(serde_json::to_value(citations::export::to_json_manifest(
            "artifact",
            &doc.id,
            Some(&doc.version_id),
            &doc.content,
            &bound_views,
        ))?)
    } else {
        None
    };

    let outcome = export::export_pdf(
        &doc,
        &input.target_path,
        &pdf_bytes,
        input.allow_overwrite,
        include_sources_markdown,
        include_sources_json,
        manifest_value,
        &sources,
    )?;

    Ok(ArtifactExportResult {
        path: outcome.written_path,
        bytes_written: outcome.bytes_written as u64,
        sha256: outcome.sha256,
        mode: ArtifactExportMode::Pdf,
        sidecar_path: outcome.sidecar_paths.into_iter().next(),
        warnings: outcome.warnings,
    })
}

pub(crate) fn validate_pdf_export_preview(
    doc: &ArtifactDocument,
    input: &ArtifactExportInput,
) -> AppResult<()> {
    let print_html = input
        .pdf_html
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AppError::invalid("PDF 导出缺少待打印的页面内容"))?;
    let expected_digest = input
        .preview_digest
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::invalid("PDF 导出缺少有效的预览摘要，请重新打开导出预览后再确认")
        })?;
    let actual_preview = export::inspect_export_preview_with_print_payload(
        doc,
        ArtifactExportMode::Pdf,
        &input.preview_page_breaks,
        &input.known_local_paths,
        Some(print_html),
    );
    if actual_preview.digest != expected_digest {
        return Err(AppError::invalid(
            "PDF 导出预览摘要已过期、打印内容被篡改或作品版本已变化，请重新预览后再确认导出",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn execute_export(
    doc: &ArtifactDocument,
    sources: &[SourceAttributionEntry],
    input: &ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    execute_export_with_bindings(doc, sources, &[], input)
}

pub(crate) fn execute_export_with_bindings(
    doc: &ArtifactDocument,
    sources: &[SourceAttributionEntry],
    bound_views: &[citations::SourceBindingView],
    input: &ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let include_sources_markdown = matches!(input.sources_format, ArtifactExportSourcesFormat::Markdown);
    let include_sources_json = matches!(input.sources_format, ArtifactExportSourcesFormat::Json);
    if let Some(expected_digest) = input
        .preview_digest
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let actual = export::inspect_export_preview_with_print_payload(
            doc,
            input.mode,
            &input.preview_page_breaks,
            &input.known_local_paths,
            input
                .pdf_html
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
        );
        if actual.digest != expected_digest {
            return Err(AppError::invalid(
                "导出预览摘要已过期或作品版本已变化，请重新打开导出预览后再确认导出",
            ));
        }
    }
    let manifest_value = if !bound_views.is_empty() {
        Some(serde_json::to_value(citations::export::to_json_manifest(
            "artifact",
            &doc.id,
            Some(&doc.version_id),
            &doc.content,
            bound_views,
        ))?)
    } else {
        None
    };

    let outcome = match input.mode {
        ArtifactExportMode::Png => {
            // Support single PNG or multi-tile long-screenshot PNG parts (A05) — never scale/truncate silently.
            let mut tiles: Vec<String> = input
                .png_tiles_base64
                .iter()
                .map(|s| {
                    s.strip_prefix("data:image/png;base64,")
                        .unwrap_or(s)
                        .trim()
                        .to_owned()
                })
                .filter(|s| !s.is_empty())
                .collect();
            if tiles.is_empty() {
                let encoded = input
                    .png_base64
                    .as_deref()
                    .ok_or_else(|| AppError::invalid("PNG export requires rendered pngBase64 data"))?;
                tiles.push(
                    encoded
                        .strip_prefix("data:image/png;base64,")
                        .unwrap_or(encoded)
                        .trim()
                        .to_owned(),
                );
            }
            // Reject oversized base64 payloads BEFORE allocating the decoded buffer.
            const MAX_PNG_BASE64_BYTES: usize = (export::format::MAX_PNG_BYTES / 3 + 1) * 4 + 16;
            let mut decoded_tiles: Vec<Vec<u8>> = Vec::with_capacity(tiles.len());
            for (idx, tile) in tiles.iter().enumerate() {
                if tile.len() > MAX_PNG_BASE64_BYTES {
                    return Err(AppError::invalid(format!(
                        "PNG 第 {} 片超过 20 MiB 上限",
                        idx + 1
                    )));
                }
                let bytes = BASE64_STANDARD
                    .decode(tile)
                    .map_err(|_| AppError::invalid(format!("PNG 第 {} 片 base64 数据无效", idx + 1)))?;
                decoded_tiles.push(bytes);
            }
            let mut first_outcome: Option<export::ExportOutcome> = None;
            let mut extra_paths: Vec<String> = Vec::new();
            for (idx, bytes) in decoded_tiles.iter().enumerate() {
                let tile_target = if idx == 0 {
                    input.target_path.clone()
                } else {
                    let path = std::path::Path::new(&input.target_path);
                    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("export");
                    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("png");
                    let parent = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                    parent
                        .join(format!("{stem}-part{}.{ext}", idx + 1))
                        .to_string_lossy()
                        .into_owned()
                };
                let outcome = export::export_png(
                    doc,
                    &tile_target,
                    bytes,
                    input.allow_overwrite,
                    idx == 0 && include_sources_markdown,
                    idx == 0 && include_sources_json,
                    if idx == 0 { manifest_value.clone() } else { None },
                    if idx == 0 { sources } else { &[] },
                )?;
                if idx == 0 {
                    first_outcome = Some(outcome);
                } else {
                    extra_paths.push(outcome.written_path);
                }
            }
            let mut outcome = first_outcome.ok_or_else(|| AppError::invalid("PNG 分片为空"))?;
            if !extra_paths.is_empty() {
                outcome.warnings.push(format!(
                    "长截图已按 {} 片完整导出（未压缩截断）；其余分片：{}",
                    extra_paths.len() + 1,
                    extra_paths.join("、")
                ));
            }
            outcome
        }
        ArtifactExportMode::Raw => {
            if matches!(doc.r#type, ArtifactType::Html | ArtifactType::Svg)
                && !input.acknowledge_raw_untrusted
            {
                return Err(AppError::invalid(
                    "原始 HTML/SVG 导出未经安全净化，请先确认风险或改用安全静态副本导出",
                ));
            }
            if doc.r#type == ArtifactType::Markdown && !bound_views.is_empty() {
                let with_footnotes =
                    citations::export::to_markdown_footnotes(&doc.content, bound_views);
                export::export_artifact_with_override(
                    doc,
                    &ExportRequest {
                        target_path: input.target_path.clone(),
                        mode: ExportMode::Raw,
                        allow_overwrite: input.allow_overwrite,
                        include_sources_markdown,
                        include_sources_json,
                    },
                    Some(&with_footnotes),
                    None,
                    manifest_value,
                    sources,
                )?
            } else {
                export::export_artifact(
                    doc,
                    &ExportRequest {
                        target_path: input.target_path.clone(),
                        mode: ExportMode::Raw,
                        allow_overwrite: input.allow_overwrite,
                        include_sources_markdown,
                        include_sources_json,
                    },
                    None,
                    manifest_value,
                    sources,
                )?
            }
        }
        ArtifactExportMode::SafeStatic => export::export_artifact(
            doc,
            &ExportRequest {
                target_path: input.target_path.clone(),
                mode: ExportMode::SafeStatic,
                allow_overwrite: input.allow_overwrite,
                include_sources_markdown,
                include_sources_json,
            },
            None,
            manifest_value,
            sources,
        )?,
        ArtifactExportMode::Pdf => {
            return Err(AppError::invalid("PDF 导出请通过 artifact_export_pdf 命令调用"));
        }
        ArtifactExportMode::Zip => {
            return Err(AppError::invalid("离线 ZIP 导出请通过 artifact_export_zip 命令调用"));
        }
        ArtifactExportMode::Pptx => {
            return Err(AppError::invalid("可编辑 PPTX 导出请通过 artifact_export_pptx 命令调用"));
        }
    };

    Ok(ArtifactExportResult {
        path: outcome.written_path,
        bytes_written: outcome.bytes_written as u64,
        sha256: outcome.sha256,
        mode: input.mode,
        sidecar_path: outcome.sidecar_paths.into_iter().next(),
        warnings: outcome.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()))
    }

    #[test]
    fn commands_create_update_read_history_and_revert() {
        let state = state();
        let conversation =
            repo::conversation::create(&*state.db.lock().unwrap(), "Artifacts").unwrap();
        let created = repo::artifact::create(
            &*state.db.lock().unwrap(),
            &state.data_dir,
            &conversation.id,
            ArtifactType::Markdown,
            "Plan",
            "# Plan",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let listed = repo::artifact::list(&*state.db.lock().unwrap(), &conversation.id).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);

        let updated = repo::artifact::update(
            &*state.db.lock().unwrap(),
            &state.data_dir,
            &created.id,
            &created.version_id,
            "# Edited",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            repo::artifact::read(
                &*state.db.lock().unwrap(),
                &state.data_dir,
                &created.id,
                None
            )
            .unwrap()
            .content,
            "# Edited"
        );
        assert_eq!(
            repo::artifact::history(&*state.db.lock().unwrap(), &created.id)
                .unwrap()
                .len(),
            2
        );
        assert!(repo::artifact::update(
            &*state.db.lock().unwrap(),
            &state.data_dir,
            &created.id,
            &created.version_id,
            "stale",
            "user",
            None,
            None,
            None,
            None,
        )
        .is_err());
        let reverted = repo::artifact::revert(
            &*state.db.lock().unwrap(),
            &state.data_dir,
            &created.id,
            &updated.version_id,
            &created.version_id,
        )
        .unwrap();
        assert_eq!(reverted.content, "# Plan");
    }

    #[test]
    fn artifact_versions_cascade_with_their_conversation() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conversation = repo::conversation::create(&conn, "Delete").unwrap();
        let artifact = repo::artifact::create(
            &conn,
            &state.data_dir,
            &conversation.id,
            ArtifactType::Markdown,
            "Plan",
            "# Plan",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        repo::conversation::delete(&conn, &conversation.id).unwrap();
        assert!(repo::artifact::history(&conn, &artifact.id).is_err());
        let versions: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_versions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(versions, 0);
    }

    #[test]
    fn artifact_commands_do_not_require_any_provider() {
        let state = state();
        let conversation =
            repo::conversation::create(&*state.db.lock().unwrap(), "offline").unwrap();
        let document = repo::artifact::create(
            &*state.db.lock().unwrap(),
            &state.data_dir,
            &conversation.id,
            ArtifactType::Markdown,
            "Offline notes",
            "Local only",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(document.content, "Local only");
        let count: i64 = state
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM providers", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn revert_target_version_creates_v4_matching_v2_while_preserving_history() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, "Revert Matrix").unwrap();
        let v1 = repo::artifact::create(&conn, &state.data_dir, &conv.id, ArtifactType::Markdown, "Spec", "version 1", None, "user", None, None, None, None).unwrap();
        let v2 = repo::artifact::update(&conn, &state.data_dir, &v1.id, &v1.version_id, "version 2", "agent", None, None, None, None).unwrap();
        let v3 = repo::artifact::update(&conn, &state.data_dir, &v1.id, &v2.version_id, "version 3", "user", None, None, None, None).unwrap();

        // Simulate previewing v1 while clicking revert on v2 (current is v3).
        let v4 = repo::artifact::revert(&conn, &state.data_dir, &v1.id, &v3.version_id, &v2.version_id).unwrap();
        assert_eq!(v4.content, "version 2");
        assert_ne!(v4.version_id, v2.version_id);
        assert_ne!(v4.version_id, v3.version_id);
        assert_eq!(repo::artifact::history(&conn, &v1.id).unwrap().len(), 4);
        assert_eq!(repo::artifact::read(&conn, &state.data_dir, &v1.id, Some(&v1.version_id)).unwrap().content, "version 1");
        assert_eq!(repo::artifact::read(&conn, &state.data_dir, &v1.id, Some(&v3.version_id)).unwrap().content, "version 3");
    }

    #[test]
    fn raw_html_export_requires_explicit_acknowledgement() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, "Export").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &state.data_dir,
            &conv.id,
            ArtifactType::Html,
            "Page",
            "<!doctype html><html><body><script>alert(1)</script><h1>Ok</h1></body></html>",
            Some("html"),
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-cmd-export-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out_path = dir.join("out.html").to_string_lossy().into_owned();

        // Unacknowledged raw HTML must be rejected.
        assert!(execute_export(
            &doc,
            &[],
            &ArtifactExportInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                version_id: Some(doc.version_id.clone()),
                target_path: out_path.clone(),
                mode: ArtifactExportMode::Raw,
                allow_overwrite: false,
                sources_format: ArtifactExportSourcesFormat::None,
                acknowledge_raw_untrusted: false,
                png_base64: None,
                pdf_html: None,
                png_tiles_base64: Vec::new(),
                preview_digest: None,
                preview_page_breaks: Vec::new(),
                known_local_paths: Vec::new(),
            },
        )
        .is_err());

        // Safe static copy works cleanly without raw-risk flag.
        let safe_res = execute_export(
            &doc,
            &[],
            &ArtifactExportInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                version_id: Some(doc.version_id.clone()),
                target_path: out_path,
                mode: ArtifactExportMode::SafeStatic,
                allow_overwrite: false,
                sources_format: ArtifactExportSourcesFormat::None,
                acknowledge_raw_untrusted: false,
                png_base64: None,
                pdf_html: None,
                png_tiles_base64: Vec::new(),
                preview_digest: None,
                preview_page_breaks: Vec::new(),
                known_local_paths: Vec::new(),
            },
        )
        .unwrap();
        let written = std::fs::read_to_string(&safe_res.path).unwrap();
        assert!(written.starts_with("<!doctype html>"));
        assert!(written.contains("Content-Security-Policy"));
        assert!(!written.to_ascii_lowercase().contains("<script"));

        // Pre-decode oversized PNG base64 MUST be rejected before decoding.
        let huge_b64 = "A".repeat((export::format::MAX_PNG_BYTES / 3 + 1) * 4 + 64);
        assert!(execute_export_with_bindings(
            &doc,
            &[],
            &[],
            &ArtifactExportInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                version_id: Some(doc.version_id.clone()),
                target_path: dir.join("huge.png").to_string_lossy().into_owned(),
                mode: ArtifactExportMode::Png,
                allow_overwrite: false,
                sources_format: ArtifactExportSourcesFormat::None,
                acknowledge_raw_untrusted: false,
                png_base64: Some(huge_b64),
                pdf_html: None,
                png_tiles_base64: Vec::new(),
                preview_digest: None,
                preview_page_breaks: Vec::new(),
                known_local_paths: Vec::new(),
            },
        )
        .unwrap_err()
        .message
        .contains("20 MiB"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn markdown_export_with_bound_views_keeps_sidecar_sources_and_flattens_json_manifest() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, "MdExport").unwrap();
        let doc = repo::artifact::create(
            &conn,
            &state.data_dir,
            &conv.id,
            ArtifactType::Markdown,
            "报告",
            "正文引用 [^A1] 和 [^B9]。",
            None,
            "agent",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let now = repo::now_ms();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, domain, retrieved_at, provider_display_name, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('snap-md-1', 'manual', '公开季报', 'https://example.org/q', 'example.org', ?1, 'Exa · 默认', '增速 +9%', 'searchSnippet', 1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
             VALUES (?1, ?2, ?3, 'snap-md-1', 'A1', 'manual', 0, 'verified', ?4)",
            rusqlite::params![repo::new_id(), doc.id, doc.version_id, now],
        )
        .unwrap();
        let sources = repo::artifact::load_version_sources(&conn, &doc.id, &doc.version_id).unwrap();
        let bound = citations::binding::list_version_sources(&conn, &doc.id, &doc.version_id).unwrap();
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-md-sidecar-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();

        let res = execute_export_with_bindings(
            &doc,
            &sources,
            &bound,
            &ArtifactExportInput {
                conversation_id: conv.id.clone(),
                artifact_id: doc.id.clone(),
                version_id: Some(doc.version_id.clone()),
                target_path: dir.join("rep.md").to_string_lossy().into_owned(),
                mode: ArtifactExportMode::Raw,
                allow_overwrite: false,
                sources_format: ArtifactExportSourcesFormat::Markdown,
                acknowledge_raw_untrusted: false,
                png_base64: None,
                pdf_html: None,
                png_tiles_base64: Vec::new(),
                preview_digest: None,
                preview_page_breaks: Vec::new(),
                known_local_paths: Vec::new(),
            },
        )
        .unwrap();
        let md_text = std::fs::read_to_string(&res.path).unwrap();
        assert!(md_text.contains("[A1]"));
        assert!(md_text.contains("来源待核实"));
        let sidecar = std::fs::read_to_string(res.sidecar_path.unwrap()).unwrap();
        assert!(sidecar.contains("公开季报"));
        assert!(!sidecar.contains("暂无已绑定"));

        // Chart JSON manifest must flatten top-level `sources` as an array (never nested object).
        let chart_doc = repo::artifact::create(
            &conn,
            &state.data_dir,
            &conv.id,
            ArtifactType::Chart,
            "图表",
            r#"{"schemaVersion":1,"kind":"bar","categories":["Q1"],"series":[{"name":"收入","values":[1]}]}"#,
            None,
            "agent",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let json_res = execute_export_with_bindings(
            &chart_doc,
            &sources,
            &bound,
            &ArtifactExportInput {
                conversation_id: conv.id,
                artifact_id: chart_doc.id.clone(),
                version_id: Some(chart_doc.version_id.clone()),
                target_path: dir.join("chart.json").to_string_lossy().into_owned(),
                mode: ArtifactExportMode::Raw,
                allow_overwrite: false,
                sources_format: ArtifactExportSourcesFormat::Json,
                acknowledge_raw_untrusted: false,
                png_base64: None,
                pdf_html: None,
                png_tiles_base64: Vec::new(),
                preview_digest: None,
                preview_page_breaks: Vec::new(),
                known_local_paths: Vec::new(),
            },
        )
        .unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&json_res.path).unwrap()).unwrap();
        assert!(parsed["sources"].is_array());
        assert_eq!(parsed["sources"].as_array().unwrap().len(), 1);
        let sidecar_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(json_res.sidecar_path.unwrap()).unwrap()).unwrap();
        assert!(sidecar_json["sources"].is_array());
        assert_eq!(sidecar_json["sources"].as_array().unwrap().len(), 1);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sanitize_default_export_file_name_guards_input() {
        assert_eq!(
            sanitize_default_export_file_name(Some("report.md"), Some("md")),
            "report.md"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("report"), Some(".MD")),
            "report.md"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("月报-v1"), Some("pdf")),
            "月报-v1.pdf"
        );
        assert_eq!(
            sanitize_default_export_file_name(None, Some("html")),
            "artifact.html"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some(""), Some("svg")),
            "artifact.svg"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("../evil.md"), Some("md")),
            "artifact.md"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("dir\\report.md"), Some("md")),
            "artifact.md"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("dir/report.md"), Some("md")),
            "artifact.md"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("CON"), Some("txt")),
            "artifact.txt"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("notes"), Some("invalid!ext")),
            "notes.txt"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("notes"), None),
            "notes.txt"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("notes"), Some("toolongextensionname")),
            "notes.txt"
        );
        assert_eq!(
            sanitize_default_export_file_name(Some("bad\0name"), Some("md")),
            "artifact.md"
        );
    }

    #[test]
    fn q02r4_07_generic_artifact_update_and_revert_mark_chart_bindings_stale() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, "E04 generic paths").unwrap();
        let wb = crate::contract::SheetWorkbookSpec {
            sheets: vec![crate::contract::SheetTabSpec {
                name: "Sheet1".into(),
                column_types: vec!["text".into(), "number".into()],
                cells: vec![
                    vec!["区域".into(), "销售额".into()],
                    vec!["华东".into(), "120".into()],
                    vec!["华南".into(), "280".into()],
                ],
            }],
            column_types: vec!["text".into(), "number".into()],
            cells: Vec::new(),
            warnings: Vec::new(),
        };
        let sheet = repo::artifact::create(
            &conn,
            &state.data_dir,
            &conv.id,
            ArtifactType::Sheet,
            "源表",
            &serde_json::to_string(&wb).unwrap(),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let chart_json = r#"{"schemaVersion":1,"kind":"bar","categories":["x"],"series":[{"name":"S","values":[1]}]}"#;
        let chart = repo::artifact::create(
            &conn,
            &state.data_dir,
            &conv.id,
            ArtifactType::Chart,
            "图表",
            chart_json,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let binding = crate::commands::sheet::chart_bind_dataset_inner(
            &conn,
            &state.data_dir,
            chart.id.clone(),
            Some(sheet.id.clone()),
            sheet.version_id.clone(),
            "A1:B3".into(),
            "hash".into(),
            serde_json::json!({"x": "col0", "y": "col1"}),
        )
        .unwrap();
        let stale_of = |conn: &rusqlite::Connection| -> i64 {
            conn.query_row(
                "SELECT stale FROM chart_data_bindings WHERE id = ?1",
                [&binding.id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(stale_of(&conn), 0);

        // Generic artifact_update on the source sheet must mark dependent chart bindings stale.
        let mut wb2 = wb.clone();
        wb2.sheets[0].cells[1][1] = "200".into();
        let sheet_v2 = artifact_update_inner(
            &conn,
            &state.data_dir,
            &sheet.id,
            &sheet.version_id,
            &serde_json::to_string(&wb2).unwrap(),
            None,
            Some("generic sheet edit"),
        )
        .unwrap();
        assert_eq!(stale_of(&conn), 1);
        let recomputed =
            crate::commands::sheet::chart_recompute_binding_inner(&conn, &state.data_dir, &binding.id)
                .unwrap();
        assert!(!recomputed.stale);
        assert_eq!(stale_of(&conn), 0);

        // Generic artifact_revert must also mark dependent chart bindings stale.
        let reverted = artifact_revert_inner(
            &conn,
            &state.data_dir,
            &sheet.id,
            &sheet_v2.version_id,
            &sheet.version_id,
        )
        .unwrap();
        assert_ne!(reverted.version_id, sheet.version_id, "revert creates a new version id");
        assert_eq!(stale_of(&conn), 1);
        let recomputed =
            crate::commands::sheet::chart_recompute_binding_inner(&conn, &state.data_dir, &binding.id)
                .unwrap();
        assert!(!recomputed.stale);
        assert_eq!(stale_of(&conn), 0);

        // Generic artifact_update on the bound chart artifact itself marks its binding stale too.
        let chart_now = repo::artifact::read(&conn, &state.data_dir, &chart.id, None).unwrap();
        let mut chart_val: serde_json::Value = serde_json::from_str(&chart_now.content).unwrap();
        chart_val["title"] = serde_json::json!("重命名图表");
        artifact_update_inner(
            &conn,
            &state.data_dir,
            &chart.id,
            &chart_now.version_id,
            &serde_json::to_string(&chart_val).unwrap(),
            None,
            Some("generic chart edit"),
        )
        .unwrap();
        assert_eq!(stale_of(&conn), 1);
    }
}

#[cfg(test)]
mod q02r4_a06_pdf_digest_tests {
    use super::*;
    use crate::contract::{ArtifactExportInput, ArtifactExportSourcesFormat, ArtifactType};

    #[test]
    fn pdf_export_requires_current_preview_digest_and_rejects_stale_or_missing() {
        let conn = crate::repo::test_conn();
        let dir = std::env::temp_dir().join(format!("mc-a06-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = crate::repo::conversation::create(&conn, "PDF test").unwrap();
        let doc = crate::repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Doc",
            "# Hello",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let mut input = ArtifactExportInput {
            conversation_id: conv.id.clone(),
            artifact_id: doc.id.clone(),
            version_id: Some(doc.version_id.clone()),
            target_path: dir.join("out.pdf").to_string_lossy().into_owned(),
            mode: ArtifactExportMode::Pdf,
            allow_overwrite: false,
            sources_format: ArtifactExportSourcesFormat::None,
            acknowledge_raw_untrusted: false,
            png_base64: None,
            png_tiles_base64: Vec::new(),
            pdf_html: Some("<html><body>x</body></html>".into()),
            preview_digest: None,
            preview_page_breaks: Vec::new(),
            known_local_paths: Vec::new(),
        };
        assert!(validate_pdf_export_preview(&doc, &input).is_err(), "missing digest must be rejected");
        let preview = export::inspect_export_preview_with_print_payload(
            &doc,
            ArtifactExportMode::Pdf,
            &input.preview_page_breaks,
            &input.known_local_paths,
            input.pdf_html.as_deref(),
        );
        input.preview_digest = Some(preview.digest.clone());
        assert!(validate_pdf_export_preview(&doc, &input).is_ok());
        // Tampered pdfHtml with the same version/digest must be rejected.
        let original_html = input.pdf_html.clone();
        input.pdf_html = Some("<html><body>tampered<script>evil()</script></body></html>".into());
        let tampered = validate_pdf_export_preview(&doc, &input).unwrap_err();
        assert!(tampered.message.contains("篡改") || tampered.message.contains("预览摘要"),
            "unexpected tampered payload error: {}", tampered.message);
        input.pdf_html = original_html;
        // Missing pdfHtml is rejected even when a digest is present.
        input.pdf_html = Some("   ".into());
        assert!(validate_pdf_export_preview(&doc, &input).is_err());
        input.pdf_html = Some("<html><body>x</body></html>".into());
        // A preview digest issued without print payload cannot validate a real PDF export.
        let payloadless = export::inspect_export_preview_with_print_payload(
            &doc,
            ArtifactExportMode::Pdf,
            &input.preview_page_breaks,
            &input.known_local_paths,
            None,
        );
        input.preview_digest = Some(payloadless.digest);
        assert!(validate_pdf_export_preview(&doc, &input).is_err());
        input.preview_digest = Some(preview.digest.clone());
        // Changing known local paths or page breaks invalidates the preview digest.
        input.known_local_paths = vec!["attachments/a.png".into()];
        assert!(validate_pdf_export_preview(&doc, &input).is_err());
        input.known_local_paths = Vec::new();
        input.preview_page_breaks = vec![100];
        assert!(validate_pdf_export_preview(&doc, &input).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::contract::{
        ArtifactEditProposalCreateInput, ArtifactProposalStatus, ArtifactTargetKind, ErrorKind,
        InMemoryCredentialStore,
    };
    use std::sync::Arc;

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    fn temp_state() -> (AppState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("mc-artifact-cmd-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new_with_data_dir(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();
        (state, dir)
    }

    fn base_export_input(
        conversation_id: &str,
        artifact_id: &str,
        version_id: &str,
        mode: ArtifactExportMode,
        target_path: &str,
    ) -> ArtifactExportInput {
        ArtifactExportInput {
            conversation_id: conversation_id.into(),
            artifact_id: artifact_id.into(),
            version_id: Some(version_id.into()),
            target_path: target_path.into(),
            mode,
            allow_overwrite: false,
            sources_format: ArtifactExportSourcesFormat::None,
            acknowledge_raw_untrusted: false,
            png_base64: None,
            png_tiles_base64: Vec::new(),
            pdf_html: None,
            preview_digest: None,
            preview_page_breaks: Vec::new(),
            known_local_paths: Vec::new(),
        }
    }

    fn whole_document_target() -> ArtifactEditTarget {
        ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        }
    }

    #[test]
    fn artifact_commands_cover_crud_versions_diff_meta_branch_compare_and_proposals() {
        let (state, dir) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Artifact commands").unwrap()
        };
        let created = artifact_create(
            command_state(&state),
            conv.id.clone(),
            ArtifactType::Markdown,
            "Doc".into(),
            "line1\nline2".into(),
            Some("md".into()),
        )
        .unwrap();
        assert_eq!(created.version_number, 1);
        assert_eq!(created.language.as_deref(), Some("md"));
        let no_language = artifact_create(
            command_state(&state),
            conv.id.clone(),
            ArtifactType::Code,
            "Code".into(),
            "fn main() {}".into(),
            None,
        )
        .unwrap();
        assert_eq!(no_language.language, None);

        let listed = artifact_list(command_state(&state), conv.id.clone()).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(
            artifact_read(command_state(&state), created.id.clone(), None)
                .unwrap()
                .content,
            "line1\nline2"
        );
        assert_eq!(
            artifact_read(
                command_state(&state),
                created.id.clone(),
                Some(created.version_id.clone())
            )
            .unwrap()
            .version_id,
            created.version_id
        );
        assert_eq!(
            artifact_history(command_state(&state), created.id.clone())
                .unwrap()
                .len(),
            1
        );

        let updated = artifact_update(
            command_state(&state),
            created.id.clone(),
            created.version_id.clone(),
            "line1\nchanged".into(),
            Some("Doc v2".into()),
            Some("edit".into()),
        )
        .unwrap();
        assert_eq!(updated.version_number, 2);
        assert_eq!(updated.title, "Doc v2");
        // No-op update keeps the same version id and still succeeds.
        let noop_update = artifact_update(
            command_state(&state),
            created.id.clone(),
            updated.version_id.clone(),
            updated.content.clone(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(noop_update.version_id, updated.version_id);

        let diff = artifact_diff(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            created.version_id.clone(),
            updated.version_id.clone(),
        )
        .unwrap();
        assert_eq!(diff.artifact_id, created.id);
        assert!(!diff.identical);
        assert!(diff.to_content.contains("changed"));

        let resolved = artifact_locate_target(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            updated.version_id.clone(),
            whole_document_target(),
        )
        .unwrap();
        assert_eq!(resolved.original_fragment, "line1\nchanged");

        let labelled = artifact_set_version_meta(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            updated.version_id.clone(),
            Some("v2 label".into()),
            None,
            Some(true),
        )
        .unwrap();
        assert_eq!(labelled.label.as_deref(), Some("v2 label"));
        assert!(labelled.milestone);
        let cleared = artifact_set_version_meta(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            updated.version_id.clone(),
            Some("ignored".into()),
            Some(true),
            None,
        )
        .unwrap();
        assert_eq!(cleared.label, None);
        assert!(cleared.milestone);

        let branch = artifact_branch(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            created.version_id.clone(),
            Some("alternate".into()),
            "branch content".into(),
            Some("Branch Title".into()),
        )
        .unwrap();
        assert_eq!(branch.content, "branch content");
        assert_eq!(branch.title, "Branch Title");
        let branch_defaults = artifact_branch(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            created.version_id.clone(),
            None,
            "branch default".into(),
            None,
        )
        .unwrap();
        assert_eq!(branch_defaults.title, "Doc");

        let compared = artifact_compare_multi(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            created.version_id.clone(),
            vec![updated.version_id.clone(), branch.version_id.clone()],
        )
        .unwrap();
        assert_eq!(compared.diffs.len(), 2);
        assert!(artifact_compare_multi(
            command_state(&state),
            conv.id.clone(),
            created.id.clone(),
            created.version_id.clone(),
            Vec::new(),
        )
        .is_err());

        // Proposal lifecycle on a dedicated document: apply, no-op, reject.
        let proposal_doc = artifact_create(
            command_state(&state),
            conv.id.clone(),
            ArtifactType::Markdown,
            "Proposal Doc".into(),
            "alpha\nbeta".into(),
            None,
        )
        .unwrap();
        assert!(artifact_proposal_list(
            command_state(&state),
            conv.id.clone(),
            Some(proposal_doc.id.clone()),
        )
        .unwrap()
        .is_empty());
        let proposal = artifact_proposal_create(
            command_state(&state),
            ArtifactEditProposalCreateInput {
                conversation_id: conv.id.clone(),
                artifact_id: proposal_doc.id.clone(),
                base_version_id: proposal_doc.version_id.clone(),
                target: whole_document_target(),
                proposed_fragment: "alpha\nGAMMA".into(),
                proposed_title: Some("Proposed Title".into()),
                change_summary: Some("improve".into()),
                request_id: Some("req-proposal".into()),
                call_id: Some("call-proposal".into()),
            },
        )
        .unwrap();
        assert_eq!(proposal.status, ArtifactProposalStatus::Pending);
        let applied = artifact_proposal_apply(
            command_state(&state),
            conv.id.clone(),
            proposal.id.clone(),
        )
        .unwrap();
        assert_eq!(applied.content, "alpha\nGAMMA");
        assert_eq!(applied.title, "Proposed Title");
        assert_eq!(applied.version_number, 2);
        assert_eq!(
            artifact_proposal_apply(
                command_state(&state),
                conv.id.clone(),
                proposal.id.clone(),
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        let listed_props = artifact_proposal_list(
            command_state(&state),
            conv.id.clone(),
            None,
        )
        .unwrap();
        assert!(listed_props.iter().any(|p| {
            p.id == proposal.id && p.status == ArtifactProposalStatus::Applied
        }));

        let noop_proposal = artifact_proposal_create(
            command_state(&state),
            ArtifactEditProposalCreateInput {
                conversation_id: conv.id.clone(),
                artifact_id: proposal_doc.id.clone(),
                base_version_id: applied.version_id.clone(),
                target: whole_document_target(),
                proposed_fragment: applied.content.clone(),
                proposed_title: None,
                change_summary: None,
                request_id: None,
                call_id: None,
            },
        )
        .unwrap();
        let noop_applied = artifact_proposal_apply(
            command_state(&state),
            conv.id.clone(),
            noop_proposal.id.clone(),
        )
        .unwrap();
        assert_eq!(noop_applied.version_id, applied.version_id);
        let noop_after = repo::artifact::proposal_get(
            &state.db.lock().unwrap(),
            &conv.id,
            &noop_proposal.id,
        )
        .unwrap();
        assert_eq!(noop_after.status, ArtifactProposalStatus::Cancelled);

        let rejected_proposal = artifact_proposal_create(
            command_state(&state),
            ArtifactEditProposalCreateInput {
                conversation_id: conv.id.clone(),
                artifact_id: proposal_doc.id.clone(),
                base_version_id: applied.version_id.clone(),
                target: whole_document_target(),
                proposed_fragment: "alpha\nDELTA".into(),
                proposed_title: None,
                change_summary: Some("reject me".into()),
                request_id: None,
                call_id: None,
            },
        )
        .unwrap();
        let rejected = artifact_proposal_reject(
            command_state(&state),
            conv.id.clone(),
            rejected_proposal.id.clone(),
        )
        .unwrap();
        assert_eq!(rejected.status, ArtifactProposalStatus::Rejected);

        let reverted = artifact_revert(
            command_state(&state),
            proposal_doc.id.clone(),
            applied.version_id.clone(),
            proposal_doc.version_id.clone(),
        )
        .unwrap();
        assert_eq!(reverted.content, "alpha\nbeta");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifact_update_inner_cleans_created_file_on_late_failure_and_revert_missing_errors() {
        let (state, dir) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Cleanup").unwrap()
        };
        let doc = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                "Doc",
                "small",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO chart_data_bindings
                 (id, artifact_id, dataset_artifact_id, dataset_version, range_spec, script_hash, series_map_json, stale, updated_at)
                 VALUES ('bind-cleanup', ?1, NULL, 'v1', 'A1:B2', 'hash', '{}', 0, 1)",
                [&doc.id],
            )
            .unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_chart_bindings_update BEFORE UPDATE ON chart_data_bindings
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        }
        let big = "x".repeat(256 * 1024 + 16);
        let err = {
            let conn = state.db.lock().unwrap();
            artifact_update_inner(
                &conn,
                &dir,
                &doc.id,
                &doc.version_id,
                &big,
                None,
                Some("big update"),
            )
            .unwrap_err()
        };
        assert!(err.message.contains("boom") || err.kind != ErrorKind::Invalid);
        let artifacts_dir = dir.join("artifacts");
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        std::fs::write(artifacts_dir.join("keep.log"), b"keep").unwrap();
        let artifact_files: Vec<_> = std::fs::read_dir(dir.join("artifacts"))
            .map(|it| {
                it.filter_map(Result::ok)
                    .filter(|entry| entry.file_name().to_string_lossy().ends_with(".txt"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(artifact_files.is_empty(), "created file should be cleaned up on rollback");
        let current = repo::artifact::read(&state.db.lock().unwrap(), &dir, &doc.id, None).unwrap();
        assert_eq!(current.version_id, doc.version_id);
        assert_eq!(current.content, "small");

        let err = artifact_revert_inner(
            &state.db.lock().unwrap(),
            &dir,
            "missing-artifact",
            "v1",
            "v2",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifact_export_preview_and_zip_commands_cover_auto_assets_and_local_assets() {
        let (state, dir) = temp_state();
        let (project_id, conv_id, html) = {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "Asset Project", None, None).unwrap();
            let conv =
                repo::conversation::create_or_reuse_empty(&conn, "Project chat", Some(&project.id))
                    .unwrap();
            let html = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Html,
                "Asset page",
                "<html><body><img src=\"assets/logo.png\"><img src=\"orig.png\"><img src=\"missing.png\"><img src=\"absent.png\"></body></html>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            (project.id, conv.id, html)
        };

        let make_asset = |bytes: &[u8], original: &str, confirmed: bool| {
            let stored = if confirmed {
                Some(
                    crate::attachments::store::store_bytes(
                        &dir,
                        bytes,
                        crate::attachments::sniff::AssetKind::Png,
                    )
                    .unwrap(),
                )
            } else {
                None
            };
            let conn = state.db.lock().unwrap();
            let record = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: stored
                        .as_ref()
                        .map(|s| s.sha256.as_str())
                        .unwrap_or("00000000000000000000000000000000000000000000000000000000000000aa"),
                    original_name: original,
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: stored.as_ref().map(|s| s.size_bytes).unwrap_or(bytes.len() as u64),
                    relative_path: stored
                        .as_ref()
                        .map(|s| s.relative_path.as_str())
                        .unwrap_or("attachments/objects/00/00/missing.png"),
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed,
                },
            )
            .unwrap();
            record
        };
        let logo = make_asset(b"LOGO-BYTES", "logo.png", true);
        let brand = make_asset(b"BRAND-BYTES", "orig.png", true);
        // Same name as a referenced asset but unconfirmed: must be skipped by auto-resolution.
        let unconfirmed = make_asset(b"UNCONFIRMED", "logo.png", false);
        // Confirmed and referenced, but its object blob is missing: read failure is skipped.
        let missing = {
            let conn = state.db.lock().unwrap();
            repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: "00000000000000000000000000000000000000000000000000000000000000bb",
                    original_name: "missing.png",
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: 7,
                    relative_path: "attachments/objects/00/00/missing.png",
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap()
        };
        let unused = make_asset(b"UNUSED", "unused.png", true);
        {
            let conn = state.db.lock().unwrap();
            repo::asset::attach_to_project(&conn, &project_id, &logo.id, None, None, false).unwrap();
            repo::asset::attach_to_project(
                &conn,
                &project_id,
                &brand.id,
                Some("Brand Logo"),
                None,
                false,
            )
            .unwrap();
            repo::asset::attach_to_project(&conn, &project_id, &unconfirmed.id, None, None, false)
                .unwrap();
            repo::asset::attach_to_project(&conn, &project_id, &missing.id, None, None, false)
                .unwrap();
            repo::asset::attach_to_project(&conn, &project_id, &unused.id, None, None, false)
                .unwrap();
        }

        // Preview command: PDF requires print HTML, normal modes accept omitted optional args.
        assert!(artifact_export_preview(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            None,
            ArtifactExportMode::Pdf,
            None,
            None,
            None,
        )
        .unwrap_err()
        .message
        .contains("pdfHtml"));
        assert!(artifact_export_preview(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            None,
            ArtifactExportMode::Pdf,
            None,
            None,
            Some("   ".into()),
        )
        .is_err());
        let pdf_preview = artifact_export_preview(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            Some(html.version_id.clone()),
            ArtifactExportMode::Pdf,
            Some(vec![120]),
            Some(vec!["assets/logo.png".into()]),
            Some("<html><body>print</body></html>".into()),
        )
        .unwrap();
        assert_eq!(pdf_preview.mode, ArtifactExportMode::Pdf);
        assert_eq!(pdf_preview.page_breaks, vec![120]);
        assert!(!pdf_preview.digest.is_empty());
        let safe_preview = artifact_export_preview(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            None,
            ArtifactExportMode::SafeStatic,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(safe_preview.mode, ArtifactExportMode::SafeStatic);
        assert!(safe_preview.page_breaks.is_empty());
        assert!(safe_preview
            .missing_images
            .contains(&"assets/logo.png".to_string()));
        assert!(artifact_export_preview(
            command_state(&state),
            conv_id.clone(),
            "missing".into(),
            None,
            ArtifactExportMode::Raw,
            None,
            None,
            None,
        )
        .is_err());

        // Auto-resolve confirmed project assets referenced by the document.
        let zip_path = dir.join("auto.zip").to_string_lossy().into_owned();
        let manifest = artifact_export_zip(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            None,
            zip_path.clone(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            std::fs::canonicalize(&manifest.written_path).unwrap(),
            std::fs::canonicalize(&zip_path).unwrap()
        );
        assert!(manifest
            .entries
            .iter()
            .any(|e| e.source_ref.as_deref() == Some("logo.png")));
        assert!(manifest
            .entries
            .iter()
            .any(|e| e.source_ref.as_deref() == Some("orig.png")));
        assert!(manifest
            .entries
            .iter()
            .all(|e| e.source_ref.as_deref() != Some("missing.png")));

        // Explicit local assets skip auto-resolution and are base64-decoded.
        let explicit_path = dir.join("explicit.zip").to_string_lossy().into_owned();
        let explicit = artifact_export_zip(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            Some(html.version_id.clone()),
            explicit_path.clone(),
            Some(true),
            Some(vec![(
                "inline.png".into(),
                base64::engine::general_purpose::STANDARD.encode(b"INLINE"),
            )]),
        )
        .unwrap();
        assert!(explicit
            .entries
            .iter()
            .any(|e| e.source_ref.as_deref() == Some("inline.png")));

        let empty_assets_path = dir.join("empty-assets.zip").to_string_lossy().into_owned();
        let empty_assets = artifact_export_zip(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            None,
            empty_assets_path,
            None,
            Some(Vec::new()),
        )
        .unwrap();
        assert!(empty_assets
            .entries
            .iter()
            .any(|e| e.source_ref.as_deref() == Some("logo.png")));

        let bad_assets = artifact_export_zip(
            command_state(&state),
            conv_id.clone(),
            html.id.clone(),
            None,
            dir.join("bad-assets.zip").to_string_lossy().into_owned(),
            None,
            Some(vec![("bad.png".into(), "!!!not-base64".into())]),
        )
        .unwrap_err();
        assert!(bad_assets.message.contains("base64"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn execute_export_with_bindings_covers_preview_digest_png_modes_raw_ack_and_errors() {
        let (state, dir) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Exports").unwrap()
        };
        let svg = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Svg,
                "Icon",
                "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"2\" height=\"2\"/></svg>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let html = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Html,
                "Page",
                "<html><body><script>alert(1)</script>ok</body></html>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let png = crate::attachments::capture::encode_rgba_png(2, 2, &[255; 16]).unwrap();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png);

        // Preview digest success + mismatch rejection.
        let preview = export::inspect_export_preview_with_print_payload(
            &svg,
            ArtifactExportMode::Raw,
            &[],
            &[],
            None,
        );
        let mut digest_input = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Raw,
            dir.join("digest.svg").to_string_lossy().as_ref(),
        );
        digest_input.acknowledge_raw_untrusted = true;
        digest_input.preview_digest = Some(preview.digest.clone());
        let ok = execute_export_with_bindings(&svg, &[], &[], &digest_input).unwrap();
        assert!(std::path::Path::new(&ok.path).exists());
        let mut stale_input = digest_input.clone();
        stale_input.target_path = dir.join("stale.svg").to_string_lossy().into_owned();
        stale_input.preview_digest = Some("stale-digest".into());
        assert!(execute_export_with_bindings(&svg, &[], &[], &stale_input)
            .unwrap_err()
            .message
            .contains("预览摘要"));

        // Single PNG with data URI prefix.
        let mut single = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Png,
            dir.join("single.png").to_string_lossy().as_ref(),
        );
        single.png_base64 = Some(format!("data:image/png;base64,{png_b64}"));
        let single_res = execute_export_with_bindings(&svg, &[], &[], &single).unwrap();
        assert_eq!(single_res.mode, ArtifactExportMode::Png);
        assert_eq!(std::fs::read(&single_res.path).unwrap(), png);
        assert!(single_res.warnings.is_empty());

        // Single PNG without prefix.
        let mut raw_b64 = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Png,
            dir.join("raw-b64.png").to_string_lossy().as_ref(),
        );
        raw_b64.png_base64 = Some(png_b64.clone());
        assert!(execute_export_with_bindings(&svg, &[], &[], &raw_b64).is_ok());

        // Missing PNG payload and invalid base64.
        let mut missing_png = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Png,
            dir.join("missing.png").to_string_lossy().as_ref(),
        );
        assert!(execute_export_with_bindings(&svg, &[], &[], &missing_png)
            .unwrap_err()
            .message
            .contains("pngBase64"));
        missing_png.png_base64 = Some("!!!".into());
        assert!(execute_export_with_bindings(&svg, &[], &[], &missing_png)
            .unwrap_err()
            .message
            .contains("base64"));

        // Multi-tile PNG long screenshot exports all parts and appends a warning.
        let mut multi = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Png,
            dir.join("multi.png").to_string_lossy().as_ref(),
        );
        multi.png_tiles_base64 = vec![
            format!("data:image/png;base64,{png_b64}"),
            png_b64.clone(),
            "   ".into(),
        ];
        multi.sources_format = ArtifactExportSourcesFormat::Markdown;
        let multi_res = execute_export_with_bindings(&svg, &[], &[], &multi).unwrap();
        assert!(multi_res.warnings.iter().any(|w| w.contains("长截图")));
        assert!(multi_res.warnings.iter().any(|w| w.contains("2 片")));
        assert!(dir.join("multi-part2.png").exists());
        assert!(multi_res.sidecar_path.is_some());

        // Target without extension falls back to `png` for extra tiles.
        let mut no_ext = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Png,
            dir.join("noext").to_string_lossy().as_ref(),
        );
        no_ext.png_tiles_base64 = vec![png_b64.clone(), png_b64.clone()];
        let no_ext_res = execute_export_with_bindings(&svg, &[], &[], &no_ext).unwrap();
        assert!(std::path::Path::new(&no_ext_res.path).exists());
        assert!(dir.join("noext-part2.png").exists());

        // Raw HTML requires acknowledgement, then succeeds with original payload intact.
        let mut raw_html = base_export_input(
            &conv.id,
            &html.id,
            &html.version_id,
            ArtifactExportMode::Raw,
            dir.join("raw.html").to_string_lossy().as_ref(),
        );
        assert!(execute_export_with_bindings(&html, &[], &[], &raw_html).is_err());
        raw_html.acknowledge_raw_untrusted = true;
        let raw_res = execute_export_with_bindings(&html, &[], &[], &raw_html).unwrap();
        assert!(std::fs::read_to_string(&raw_res.path)
            .unwrap()
            .contains("<script>"));

        // PDF / ZIP / PPTX modes direct callers to their dedicated commands.
        for (mode, expected) in [
            (ArtifactExportMode::Pdf, "artifact_export_pdf"),
            (ArtifactExportMode::Zip, "artifact_export_zip"),
            (ArtifactExportMode::Pptx, "artifact_export_pptx"),
        ] {
            let input = base_export_input(
                &conv.id,
                &svg.id,
                &svg.version_id,
                mode,
                dir.join("mode.out").to_string_lossy().as_ref(),
            );
            let err = execute_export_with_bindings(&svg, &[], &[], &input).unwrap_err();
            assert!(err.message.contains(expected), "{mode:?}: {}", err.message);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifact_export_command_snapshots_composition_chat_and_png_wrapper() {
        let (state, dir) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Composition export").unwrap()
        };
        let chat_with = uuid::Uuid::now_v7().to_string();
        let chat_empty = uuid::Uuid::now_v7().to_string();
        let markdown = uuid::Uuid::now_v7().to_string();
        let content = serde_json::json!({
            "schemaVersion": 2,
            "components": {
                chat_with.clone(): {"name": "Assistant", "type": "Chat", "props": {"title": "Ask"}},
                chat_empty.clone(): {"name": "Empty chat", "type": "Chat", "props": {"title": "Unused"}},
                markdown.clone(): {"name": "Intro", "type": "Markdown", "props": {"content": "Hello"}}
            },
            "layout": {
                "id": "page",
                "type": "Page",
                "children": [
                    {"ref": chat_with.clone()},
                    {"ref": chat_empty.clone()},
                    {"ref": markdown.clone()}
                ]
            },
            "tray": []
        })
        .to_string();
        let comp = {
            let conn = state.db.lock().unwrap();
            let doc = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Composition,
                "Chat composition",
                &content,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            repo::component_chat::append(
                &conn,
                &doc.id,
                &chat_with,
                "Question",
                "Answer",
                &doc.version_id,
            )
            .unwrap();
            doc
        };
        let input = base_export_input(
            &conv.id,
            &comp.id,
            &comp.version_id,
            ArtifactExportMode::Raw,
            dir.join("composition.json").to_string_lossy().as_ref(),
        );
        let exported = artifact_export(command_state(&state), input).unwrap();
        let envelope: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&exported.path).unwrap()).unwrap();
        let components = &envelope["spec"]["components"];
        assert_eq!(components[&chat_with]["type"], "ChatSnapshot");
        assert_eq!(components[&chat_with]["props"]["messages"][0]["role"], "user");
        assert_eq!(components[&chat_with]["props"]["messages"][0]["text"], "Question");
        assert_eq!(
            components[&chat_with]["props"]["messages"][1]["text"],
            "Answer"
        );
        assert_eq!(components[&chat_empty]["type"], "Text");
        assert_eq!(components[&chat_empty]["props"]["text"], "Unused");
        assert_eq!(components[&markdown]["type"], "Markdown");

        // artifact_export_png forces PNG mode even when caller passes another mode.
        let svg = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Svg,
                "Png wrapper",
                "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let png = crate::attachments::capture::encode_rgba_png(1, 1, &[1, 2, 3, 255]).unwrap();
        let mut png_input = base_export_input(
            &conv.id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Raw,
            dir.join("wrapper.png").to_string_lossy().as_ref(),
        );
        png_input.png_base64 = Some(base64::engine::general_purpose::STANDARD.encode(&png));
        let result = artifact_export_png(command_state(&state), png_input).unwrap();
        assert_eq!(result.mode, ArtifactExportMode::Png);
        assert!(std::path::Path::new(&result.path).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
#[cfg(test)]
mod coverage_extra {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use std::sync::Arc;

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    fn temp_state() -> (AppState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("mc-artifact-extra-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new_with_data_dir(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();
        (state, dir)
    }

    fn base_input(
        conversation_id: &str,
        artifact_id: &str,
        version_id: &str,
        mode: ArtifactExportMode,
        target_path: &str,
    ) -> ArtifactExportInput {
        ArtifactExportInput {
            conversation_id: conversation_id.into(),
            artifact_id: artifact_id.into(),
            version_id: Some(version_id.into()),
            target_path: target_path.into(),
            mode,
            allow_overwrite: false,
            sources_format: ArtifactExportSourcesFormat::None,
            acknowledge_raw_untrusted: false,
            png_base64: None,
            png_tiles_base64: Vec::new(),
            pdf_html: None,
            preview_digest: None,
            preview_page_breaks: Vec::new(),
            known_local_paths: Vec::new(),
        }
    }

    #[test]
    fn zip_command_covers_blank_display_name_unconfirmed_and_projectless_scope() {
        let (state, dir) = temp_state();
        let (_project_id, conv_id, html) = {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "BlankNames", None, None).unwrap();
            let conv =
                repo::conversation::create_or_reuse_empty(&conn, "Chat", Some(&project.id)).unwrap();
            let html = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Html,
                "Page",
                "<html><body><img src=\"blank.png\"><img src=\"hidden.png\"></body></html>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();

            let blank = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: &"1".repeat(64),
                    original_name: "blank.png",
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: 4,
                    relative_path: "attachments/objects/11/11/blank.png",
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap();
            let stored = crate::attachments::store::store_bytes(
                &dir,
                b"BLNK",
                crate::attachments::sniff::AssetKind::Png,
            )
            .unwrap();
            let blank_real = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: &stored.sha256,
                    original_name: "blank.png",
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: stored.size_bytes,
                    relative_path: &stored.relative_path,
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap();
            let _ = blank;
            repo::asset::attach_to_project(
                &conn,
                &project.id,
                &blank_real.id,
                Some("   "),
                None,
                false,
            )
            .unwrap();

            let hidden = repo::asset::upsert_by_sha256(
                &conn,
                repo::asset::UpsertAssetInput {
                    sha256: &"2".repeat(64),
                    original_name: "hidden.png",
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: 4,
                    relative_path: "attachments/objects/22/22/hidden.png",
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap();
            conn.execute("UPDATE assets SET confirmed = 0 WHERE id = ?1", [&hidden.id])
                .unwrap();
            conn.execute(
                "INSERT INTO project_assets (project_id, asset_id, display_name, selected_for_context, added_at)
                 VALUES (?1, ?2, NULL, 0, 1)",
                rusqlite::params![project.id, hidden.id],
            )
            .unwrap();
            (project.id, conv.id, html)
        };
        let manifest = artifact_export_zip(
            command_state(&state),
            conv_id,
            html.id,
            None,
            dir.join("blank.zip").to_string_lossy().into_owned(),
            Some(true),
            None,
        )
        .unwrap();
        assert!(manifest
            .entries
            .iter()
            .any(|e| e.source_ref.as_deref() == Some("blank.png")));
        assert!(manifest
            .entries
            .iter()
            .all(|e| e.source_ref.as_deref() != Some("hidden.png")));

        // Conversation without a project is skipped cleanly.
        let plain = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "No project").unwrap();
            let art = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Html,
                "Plain",
                "<html><body>x</body></html>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            (conv.id, art)
        };
        let manifest = artifact_export_zip(
            command_state(&state),
            plain.0,
            plain.1.id,
            None,
            dir.join("plain.zip").to_string_lossy().into_owned(),
            None,
            None,
        )
        .unwrap();
        assert!(manifest
            .entries
            .iter()
            .all(|e| e.source_ref.is_none()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_composition_legacy_version_and_digest_pdf_html_filter() {
        let (state, dir) = temp_state();
        let (conv_id, legacy, svg) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "Legacy").unwrap();
            let legacy = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Composition,
                "Legacy comp",
                r#"{"schemaVersion":1,"root":{"id":"r","type":"Page","children":[]}}"#,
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
                "Icon",
                "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            (conv.id, legacy, svg)
        };

        let input = base_input(
            &conv_id,
            &legacy.id,
            &legacy.version_id,
            ArtifactExportMode::Raw,
            dir.join("legacy.json").to_string_lossy().as_ref(),
        );
        let result = artifact_export(command_state(&state), input).unwrap();
        assert!(std::path::Path::new(&result.path).exists());

        let mut digest_input = base_input(
            &conv_id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Raw,
            dir.join("svg-print.svg").to_string_lossy().as_ref(),
        );
        digest_input.acknowledge_raw_untrusted = true;
        digest_input.pdf_html = Some("<html><body>print</body></html>".into());
        digest_input.preview_digest = Some("stale".into());
        assert!(execute_export_with_bindings(&svg, &[], &[], &digest_input)
            .unwrap_err()
            .message
            .contains("预览摘要"));

        let preview = export::inspect_export_preview_with_print_payload(
            &svg,
            ArtifactExportMode::Raw,
            &[],
            &[],
            Some("<html><body>print</body></html>"),
        );
        digest_input.preview_digest = Some(preview.digest);
        let ok = execute_export_with_bindings(&svg, &[], &[], &digest_input).unwrap();
        assert!(std::path::Path::new(&ok.path).exists());

        let mut blank_pdf_html = digest_input.clone();
        blank_pdf_html.target_path = dir.join("svg-blank.svg").to_string_lossy().into_owned();
        blank_pdf_html.pdf_html = Some("   ".into());
        blank_pdf_html.preview_digest = Some("stale".into());
        assert!(execute_export_with_bindings(&svg, &[], &[], &blank_pdf_html).is_err());

        // PNG export propagation error after base64 decode (target exists, no overwrite).
        let existing_png = dir.join("exists.png");
        std::fs::write(&existing_png, b"existing").unwrap();
        let png = crate::attachments::capture::encode_rgba_png(1, 1, &[1, 2, 3, 255]).unwrap();
        let mut png_input = base_input(
            &conv_id,
            &svg.id,
            &svg.version_id,
            ArtifactExportMode::Png,
            existing_png.to_string_lossy().as_ref(),
        );
        png_input.png_base64 = Some(base64::engine::general_purpose::STANDARD.encode(&png));
        assert!(execute_export_with_bindings(&svg, &[], &[], &png_input).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
