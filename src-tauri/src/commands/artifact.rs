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