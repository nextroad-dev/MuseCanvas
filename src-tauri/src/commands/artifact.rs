//! Artifact CRUD, targeted edit proposal, version comparison, and export commands.
//! Versions remain immutable; edits and proposals enforce conversation scope and base-version checks.

use super::conversation::lock_db;
use crate::citations;
use crate::contract::{
    AppError, AppResult, ArtifactDiff, ArtifactDocument, ArtifactEditProposal,
    ArtifactEditProposalCreateInput, ArtifactEditTarget, ArtifactExportInput,
    ArtifactExportMode, ArtifactExportPathSelection, ArtifactExportResult,
    ArtifactExportSourcesFormat, ArtifactSummary, ArtifactTargetResolved, ArtifactType,
    ArtifactVersion,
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
    artifact_list_impl(&state, &conversation_id)
}

fn artifact_list_impl(state: &AppState, conversation_id: &str) -> AppResult<Vec<ArtifactSummary>> {
    repo::artifact::list(&*lock_db(state)?, conversation_id)
}

#[tauri::command]
pub fn artifact_read(
    state: State<'_, AppState>,
    artifact_id: String,
    version_id: Option<String>,
) -> AppResult<ArtifactDocument> {
    artifact_read_impl(&state, &artifact_id, version_id.as_deref())
}

fn artifact_read_impl(
    state: &AppState,
    artifact_id: &str,
    version_id: Option<&str>,
) -> AppResult<ArtifactDocument> {
    repo::artifact::read(&*lock_db(state)?, &state.data_dir, artifact_id, version_id)
}

#[tauri::command]
pub fn artifact_history(
    state: State<'_, AppState>,
    artifact_id: String,
) -> AppResult<Vec<ArtifactVersion>> {
    artifact_history_impl(&state, &artifact_id)
}

fn artifact_history_impl(state: &AppState, artifact_id: &str) -> AppResult<Vec<ArtifactVersion>> {
    repo::artifact::history(&*lock_db(state)?, artifact_id)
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
    artifact_create_impl(
        &state,
        &conversation_id,
        artifact_type,
        &title,
        &content,
        language.as_deref(),
    )
}

fn artifact_create_impl(
    state: &AppState,
    conversation_id: &str,
    artifact_type: ArtifactType,
    title: &str,
    content: &str,
    language: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(state)?;
    let doc = repo::artifact::create(
        &conn,
        &state.data_dir,
        conversation_id,
        artifact_type,
        title,
        content,
        language,
        "user",
        None,
        None,
        None,
        None,
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    Ok(doc)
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
    artifact_update_impl(
        &state,
        &artifact_id,
        &base_version_id,
        &content,
        title.as_deref(),
        change_summary.as_deref(),
    )
}

fn artifact_update_impl(
    state: &AppState,
    artifact_id: &str,
    base_version_id: &str,
    content: &str,
    title: Option<&str>,
    change_summary: Option<&str>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(state)?;
    let doc = repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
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
    )?;
    let _ = crate::local_search::index::upsert_artifact(&conn, &state.data_dir, &doc.id);
    Ok(doc)
}

#[tauri::command]
pub fn artifact_revert(
    state: State<'_, AppState>,
    artifact_id: String,
    base_version_id: String,
    target_version_id: String,
) -> AppResult<ArtifactDocument> {
    artifact_revert_impl(&state, &artifact_id, &base_version_id, &target_version_id)
}

fn artifact_revert_impl(
    state: &AppState,
    artifact_id: &str,
    base_version_id: &str,
    target_version_id: &str,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(state)?;
    let owner: String = conn.query_row(
        "SELECT conversation_id FROM artifacts WHERE id = ?1",
        [artifact_id],
        |row| row.get(0),
    )?;
    let doc = repo::artifact::revert_with_hook(
        &conn,
        &state.data_dir,
        &owner,
        artifact_id,
        base_version_id,
        target_version_id,
        |tx, art_id, from_ver, to_ver, content| {
            citations::binding::restore_version_bindings(tx, art_id, from_ver, to_ver)?;
            citations::binding::revalidate_version_bindings(tx, art_id, to_ver, content)?;
            Ok(())
        },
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
    artifact_diff_impl(
        &state,
        &conversation_id,
        &artifact_id,
        &from_version_id,
        &to_version_id,
    )
}

fn artifact_diff_impl(
    state: &AppState,
    conversation_id: &str,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
) -> AppResult<ArtifactDiff> {
    repo::artifact::diff_versions_contract(
        &*lock_db(state)?,
        &state.data_dir,
        conversation_id,
        artifact_id,
        from_version_id,
        to_version_id,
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
    artifact_locate_target_impl(&state, &conversation_id, &artifact_id, &version_id, &target)
}

fn artifact_locate_target_impl(
    state: &AppState,
    conversation_id: &str,
    artifact_id: &str,
    version_id: &str,
    target: &ArtifactEditTarget,
) -> AppResult<ArtifactTargetResolved> {
    repo::artifact::locate_target_contract(
        &*lock_db(state)?,
        &state.data_dir,
        conversation_id,
        artifact_id,
        version_id,
        target,
    )
}

#[tauri::command]
pub fn artifact_proposal_list(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: Option<String>,
) -> AppResult<Vec<ArtifactEditProposal>> {
    artifact_proposal_list_impl(&state, &conversation_id, artifact_id.as_deref())
}

fn artifact_proposal_list_impl(
    state: &AppState,
    conversation_id: &str,
    artifact_id: Option<&str>,
) -> AppResult<Vec<ArtifactEditProposal>> {
    repo::artifact::proposal_list(&*lock_db(state)?, conversation_id, artifact_id)
}

#[tauri::command]
pub fn artifact_proposal_create(
    state: State<'_, AppState>,
    input: ArtifactEditProposalCreateInput,
) -> AppResult<ArtifactEditProposal> {
    artifact_proposal_create_impl(&state, &input)
}

fn artifact_proposal_create_impl(
    state: &AppState,
    input: &ArtifactEditProposalCreateInput,
) -> AppResult<ArtifactEditProposal> {
    repo::artifact::proposal_create(&*lock_db(state)?, &state.data_dir, input)
}

#[tauri::command]
pub fn artifact_proposal_apply(
    state: State<'_, AppState>,
    conversation_id: String,
    proposal_id: String,
) -> AppResult<ArtifactDocument> {
    artifact_proposal_apply_impl(&state, &conversation_id, &proposal_id)
}

fn artifact_proposal_apply_impl(
    state: &AppState,
    conversation_id: &str,
    proposal_id: &str,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(state)?;
    let (doc, _proposal, is_noop) = repo::artifact::proposal_apply_with_hook(
        &conn,
        &state.data_dir,
        conversation_id,
        proposal_id,
        |tx, art_id, from_ver, to_ver, new_content| {
            citations::binding::copy_bindings_to_version(tx, art_id, from_ver, to_ver, None)?;
            citations::binding::revalidate_version_bindings(tx, art_id, to_ver, new_content)?;
            Ok(())
        },
    )?;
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
    artifact_proposal_reject_impl(&state, &conversation_id, &proposal_id)
}

fn artifact_proposal_reject_impl(
    state: &AppState,
    conversation_id: &str,
    proposal_id: &str,
) -> AppResult<ArtifactEditProposal> {
    repo::artifact::proposal_reject(&*lock_db(state)?, conversation_id, proposal_id)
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

fn prepare_export_dialog_settings(
    default_file_name: Option<&str>,
    extension: Option<&str>,
) -> (String, String) {
    let safe_ext = sanitize_export_extension(extension);
    let safe_name = sanitize_default_export_file_name(default_file_name, Some(safe_ext.as_str()));
    (safe_ext, safe_name)
}

fn picked_dialog_path_to_buf(
    file_path: tauri_plugin_dialog::FilePath,
) -> AppResult<std::path::PathBuf> {
    file_path
        .into_path()
        .map_err(|e| AppError::invalid(format!("无法读取所选路径：{e}")))
}

fn export_path_selection_from_picked(
    path_buf: std::path::PathBuf,
) -> AppResult<ArtifactExportPathSelection> {
    let path_str = path_buf
        .to_str()
        .ok_or_else(|| AppError::invalid("所选路径包含无法识别的字符"))?
        .to_owned();
    // Windows IFileSaveDialog and macOS NSSavePanel only return an existing path
    // after the user explicitly confirms replacing it in the native dialog.
    let overwrite_confirmed = std::fs::symlink_metadata(&path_buf).is_ok();
    Ok(ArtifactExportPathSelection {
        path: path_str,
        overwrite_confirmed,
    })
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
    let (safe_ext, safe_name) =
        prepare_export_dialog_settings(default_file_name.as_deref(), extension.as_deref());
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
    let path_buf = picked_dialog_path_to_buf(file_path)?;
    Ok(Some(export_path_selection_from_picked(path_buf)?))
}

fn artifact_export_impl(
    state: &AppState,
    input: &ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let (doc, sources, bound_views) = {
        let conn = lock_db(state)?;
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
    execute_export_with_bindings(&doc, &sources, &bound_views, input)
}

#[tauri::command]
pub fn artifact_export(
    state: State<'_, AppState>,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    artifact_export_impl(&state, &input)
}

fn artifact_export_png_impl(
    state: &AppState,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let mut png_input = input;
    png_input.mode = ArtifactExportMode::Png;
    artifact_export_impl(state, &png_input)
}

#[tauri::command]
pub fn artifact_export_png(
    state: State<'_, AppState>,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    artifact_export_png_impl(&state, input)
}

struct PreparedPdfExport {
    doc: ArtifactDocument,
    sources: Vec<SourceAttributionEntry>,
    bound_views: Vec<citations::SourceBindingView>,
    include_sources_markdown: bool,
    include_sources_json: bool,
    raw_html: String,
}

fn prepare_pdf_export(
    state: &AppState,
    input: &ArtifactExportInput,
) -> AppResult<PreparedPdfExport> {
    let include_sources_markdown =
        matches!(input.sources_format, ArtifactExportSourcesFormat::Markdown);
    let include_sources_json = matches!(input.sources_format, ArtifactExportSourcesFormat::Json);

    let (doc, sources, bound_views) = {
        let conn = lock_db(state)?;
        let doc = repo::artifact::read_scoped(
            &conn,
            &state.data_dir,
            &input.conversation_id,
            &input.artifact_id,
            input.version_id.as_deref(),
        )?;
        if doc.r#type != ArtifactType::Composition {
            return Err(AppError::invalid("PDF 导出仅适用于组合页面作品"));
        }
        let sources = repo::artifact::load_version_sources(&conn, &doc.id, &doc.version_id)?;
        let bound_views =
            citations::binding::list_version_sources(&conn, &doc.id, &doc.version_id)?;
        (doc, sources, bound_views)
    };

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
        .ok_or_else(|| AppError::invalid("PDF 导出缺少待打印的页面内容"))?
        .to_owned();

    Ok(PreparedPdfExport {
        doc,
        sources,
        bound_views,
        include_sources_markdown,
        include_sources_json,
        raw_html,
    })
}

fn finish_pdf_export(
    prepared: PreparedPdfExport,
    input: &ArtifactExportInput,
    pdf_bytes: Vec<u8>,
) -> AppResult<ArtifactExportResult> {
    let manifest_value = if !prepared.bound_views.is_empty() {
        Some(serde_json::to_value(citations::export::to_json_manifest(
            "artifact",
            &prepared.doc.id,
            Some(&prepared.doc.version_id),
            &prepared.doc.content,
            &prepared.bound_views,
        ))?)
    } else {
        None
    };

    let outcome = export::export_pdf(
        &prepared.doc,
        &input.target_path,
        &pdf_bytes,
        input.allow_overwrite,
        prepared.include_sources_markdown,
        prepared.include_sources_json,
        manifest_value,
        &prepared.sources,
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

#[tauri::command]
pub async fn artifact_export_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ArtifactExportInput,
) -> AppResult<ArtifactExportResult> {
    let prepared = prepare_pdf_export(&state, &input)?;
    let pdf_bytes =
        export::pdf::render_html_to_pdf_bytes(&app, &prepared.raw_html).await?;
    finish_pdf_export(prepared, &input, pdf_bytes)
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
            let encoded = input
                .png_base64
                .as_deref()
                .ok_or_else(|| AppError::invalid("PNG export requires rendered pngBase64 data"))?;
            let stripped = encoded
                .strip_prefix("data:image/png;base64,")
                .unwrap_or(encoded)
                .trim();
            // Reject oversized base64 payloads BEFORE allocating the decoded buffer.
            const MAX_PNG_BASE64_BYTES: usize = (export::format::MAX_PNG_BYTES / 3 + 1) * 4 + 16;
            if stripped.len() > MAX_PNG_BASE64_BYTES {
                return Err(AppError::invalid("PNG payload exceeds 20 MiB limit"));
            }
            let bytes = BASE64_STANDARD
                .decode(stripped)
                .map_err(|_| AppError::invalid("PNG base64 payload is invalid"))?;
            export::export_png(
                doc,
                &input.target_path,
                &bytes,
                input.allow_overwrite,
                include_sources_markdown,
                include_sources_json,
                manifest_value,
                sources,
            )?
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
    fn export_input(
        conversation_id: &str,
        artifact_id: &str,
        version_id: Option<&str>,
        target: &str,
        mode: ArtifactExportMode,
    ) -> ArtifactExportInput {
        ArtifactExportInput {
            conversation_id: conversation_id.to_owned(),
            artifact_id: artifact_id.to_owned(),
            version_id: version_id.map(str::to_owned),
            target_path: target.to_owned(),
            mode,
            allow_overwrite: false,
            sources_format: ArtifactExportSourcesFormat::None,
            acknowledge_raw_untrusted: false,
            png_base64: None,
            pdf_html: None,
        }
    }

    fn test_export_dir(label: &str) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-cmd-{label}-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn artifact_commands_impl_cover_crud_versions_diff_locate_and_proposals() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, "Commands").unwrap();
        drop(conn);

        assert!(artifact_list_impl(&state, &conv.id).unwrap().is_empty());
        let created = artifact_create_impl(
            &state,
            &conv.id,
            ArtifactType::Markdown,
            "Plan",
            "# Plan",
            Some("markdown"),
        )
        .unwrap();
        assert_eq!(created.title, "Plan");
        assert_eq!(created.language.as_deref(), Some("markdown"));
        assert_eq!(artifact_list_impl(&state, &conv.id).unwrap().len(), 1);
        assert_eq!(
            artifact_read_impl(&state, &created.id, Some(&created.version_id))
                .unwrap()
                .content,
            "# Plan"
        );
        assert_eq!(artifact_read_impl(&state, &created.id, None).unwrap().content, "# Plan");
        assert_eq!(artifact_history_impl(&state, &created.id).unwrap().len(), 1);
        assert!(artifact_create_impl(&state, &conv.id, ArtifactType::Markdown, "  ", "x", None).is_err());

        let updated = artifact_update_impl(
            &state,
            &created.id,
            &created.version_id,
            "# Plan v2",
            Some("Renamed"),
            Some("update"),
        )
        .unwrap();
        assert_eq!(updated.title, "Renamed");
        assert_eq!(updated.content, "# Plan v2");
        assert_eq!(updated.change_summary.as_deref(), Some("update"));
        assert!(artifact_update_impl(
            &state,
            &created.id,
            &created.version_id,
            "stale",
            None,
            None,
        )
        .is_err());

        let diff = artifact_diff_impl(
            &state,
            &conv.id,
            &created.id,
            &created.version_id,
            &updated.version_id,
        )
        .unwrap();
        assert!(!diff.identical);
        assert_eq!(diff.from_content, "# Plan");
        assert_eq!(diff.to_content, "# Plan v2");

        let locate_target = crate::contract::ArtifactEditTarget {
            kind: crate::contract::ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = artifact_locate_target_impl(
            &state,
            &conv.id,
            &created.id,
            &updated.version_id,
            &locate_target,
        )
        .unwrap();
        assert_eq!(located.original_fragment, "# Plan v2");

        let paragraph_target = crate::contract::ArtifactEditTarget {
            kind: crate::contract::ArtifactTargetKind::MarkdownParagraph,
            node_id: None,
            start_line: Some(1),
            end_line: Some(1),
            paragraph_index: None,
            occurrence: None,
            heading_path: vec!["Heading".into()],
            preview_text: None,
        };
        let located_para = artifact_locate_target_impl(
            &state,
            &conv.id,
            &created.id,
            &updated.version_id,
            &paragraph_target,
        )
        .unwrap();
        assert_eq!(located_para.original_fragment, "# Plan v2");
        let out_of_bounds = crate::contract::ArtifactEditTarget {
            start_line: Some(99),
            end_line: Some(99),
            ..paragraph_target.clone()
        };
        assert!(artifact_locate_target_impl(
            &state,
            &conv.id,
            &created.id,
            &updated.version_id,
            &out_of_bounds,
        )
        .is_err());

        let create_input = ArtifactEditProposalCreateInput {
            conversation_id: conv.id.clone(),
            artifact_id: created.id.clone(),
            base_version_id: updated.version_id.clone(),
            target: paragraph_target,
            proposed_fragment: "# Plan v3".into(),
            proposed_title: None,
            change_summary: Some("propose".into()),
            request_id: None,
            call_id: None,
        };
        let proposal = artifact_proposal_create_impl(&state, &create_input).unwrap();
        assert_eq!(proposal.status, crate::contract::ArtifactProposalStatus::Pending);
        assert_eq!(artifact_proposal_list_impl(&state, &conv.id, None).unwrap().len(), 1);
        assert_eq!(
            artifact_proposal_list_impl(&state, &conv.id, Some(&created.id))
                .unwrap()
                .len(),
            1
        );

        let applied_doc = artifact_proposal_apply_impl(&state, &conv.id, &proposal.id).unwrap();
        assert_eq!(applied_doc.content, "# Plan v3");
        let applied = artifact_proposal_list_impl(&state, &conv.id, Some(&created.id))
            .unwrap()
            .into_iter()
            .find(|p| p.id == proposal.id)
            .unwrap();
        assert_eq!(applied.status, crate::contract::ArtifactProposalStatus::Applied);
        assert_eq!(applied.result_version_id.as_deref(), Some(applied_doc.version_id.as_str()));
        assert!(artifact_proposal_apply_impl(&state, &conv.id, &proposal.id).is_err());

        // No-op proposal transitions to cancelled without creating a version.
        let noop_input = ArtifactEditProposalCreateInput {
            base_version_id: applied_doc.version_id.clone(),
            proposed_fragment: "# Plan v3".into(),
            ..create_input.clone()
        };
        let noop_proposal = artifact_proposal_create_impl(&state, &noop_input).unwrap();
        let noop_doc = artifact_proposal_apply_impl(&state, &conv.id, &noop_proposal.id).unwrap();
        assert_eq!(noop_doc.version_id, applied_doc.version_id);
        let noop_state = artifact_proposal_list_impl(&state, &conv.id, None)
            .unwrap()
            .into_iter()
            .find(|p| p.id == noop_proposal.id)
            .unwrap();
        assert_eq!(noop_state.status, crate::contract::ArtifactProposalStatus::Cancelled);
        assert_eq!(noop_state.result_version_id, None);

        let reject_input = ArtifactEditProposalCreateInput {
            base_version_id: applied_doc.version_id.clone(),
            proposed_fragment: "# Plan v4".into(),
            ..create_input.clone()
        };
        let to_reject = artifact_proposal_create_impl(&state, &reject_input).unwrap();
        let rejected = artifact_proposal_reject_impl(&state, &conv.id, &to_reject.id).unwrap();
        assert_eq!(rejected.status, crate::contract::ArtifactProposalStatus::Rejected);
        assert!(artifact_proposal_reject_impl(&state, &conv.id, &to_reject.id).is_err());
        assert!(artifact_proposal_apply_impl(&state, &conv.id, &to_reject.id).is_err());

        // Stale proposal apply marks it stale.
        let stale_proposal = artifact_proposal_create_impl(&state, &reject_input).unwrap();
        let bumped = artifact_update_impl(
            &state,
            &created.id,
            &applied_doc.version_id,
            "# Plan v5",
            None,
            None,
        )
        .unwrap();
        assert!(artifact_proposal_apply_impl(&state, &conv.id, &stale_proposal.id).is_err());
        let stale_state = artifact_proposal_list_impl(&state, &conv.id, Some(&created.id))
            .unwrap()
            .into_iter()
            .find(|p| p.id == stale_proposal.id)
            .unwrap();
        assert_eq!(stale_state.status, crate::contract::ArtifactProposalStatus::Stale);
        assert_eq!(bumped.version_number, 4);

        let stale_input = ArtifactEditProposalCreateInput {
            base_version_id: created.version_id.clone(),
            ..create_input.clone()
        };
        assert!(artifact_proposal_create_impl(&state, &stale_input).is_err());

        let reverted = artifact_revert_impl(
            &state,
            &created.id,
            &bumped.version_id,
            &created.version_id,
        )
        .unwrap();
        assert_eq!(reverted.content, "# Plan");
        assert_eq!(reverted.title, "Plan");
        assert!(artifact_revert_impl(
            &state,
            &created.id,
            &reverted.version_id,
            &reverted.version_id,
        )
        .is_err());
        assert_eq!(artifact_history_impl(&state, &created.id).unwrap().len(), 5);
    }

    fn create_v2_composition_with_chats(state: &AppState, conv_id: &str) -> (ArtifactDocument, String, String) {
        let chat_with_history = "01950000-0000-7000-8000-000000000011";
        let chat_without_history = "01950000-0000-7000-8000-000000000012";
        let content = serde_json::json!({
            "schemaVersion": 2,
            "components": {
                chat_with_history: {"name": "问答一", "type": "Chat", "props": {"title": "Ask one"}},
                chat_without_history: {"name": "问答二", "type": "Chat", "props": {"title": "Ask two"}},
                "01950000-0000-7000-8000-000000000013": {"name": "正文", "type": "Markdown", "props": {"content": "hello"}}
            },
            "layout": {"id": "page", "type": "Page", "children": [
                {"ref": chat_with_history},
                {"ref": chat_without_history},
                {"ref": "01950000-0000-7000-8000-000000000013"}
            ]},
            "tray": []
        })
        .to_string();
        let doc = artifact_create_impl(
            state,
            conv_id,
            ArtifactType::Composition,
            "Composer",
            &content,
            None,
        )
        .unwrap();
        (doc, chat_with_history.to_owned(), chat_without_history.to_owned())
    }

    #[test]
    fn export_commands_cover_chat_conversion_png_and_pdf_paths() {
        let state = state();
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::create(&conn, "ExportCommands").unwrap();
        drop(conn);
        let dir = test_export_dir("artifact-export");

        let md = artifact_create_impl(
            &state,
            &conv.id,
            ArtifactType::Markdown,
            "Notes",
            "# Notes\n\nbody",
            None,
        )
        .unwrap();
        let md_out = artifact_export_impl(
            &state,
            &export_input(
                &conv.id,
                &md.id,
                Some(&md.version_id),
                &dir.join("notes.md").to_string_lossy(),
                ArtifactExportMode::Raw,
            ),
        )
        .unwrap();
        assert!(std::fs::read_to_string(&md_out.path).unwrap().contains("# Notes"));

        let (comp, chat_with_history, _chat_without_history) =
            create_v2_composition_with_chats(&state, &conv.id);
        repo::component_chat::append(
            &*state.db.lock().unwrap(),
            &comp.id,
            &chat_with_history,
            "question?",
            "answer!",
            &comp.version_id,
        )
        .unwrap();
        let comp_out = artifact_export_impl(
            &state,
            &export_input(
                &conv.id,
                &comp.id,
                Some(&comp.version_id),
                &dir.join("comp.json").to_string_lossy(),
                ArtifactExportMode::Raw,
            ),
        )
        .unwrap();
        let exported: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&comp_out.path).unwrap()).unwrap();
        let components = exported["spec"]["components"].as_object().unwrap();
        let chat_snapshot = components
            .values()
            .find(|c| c["type"] == "ChatSnapshot")
            .unwrap();
        assert_eq!(chat_snapshot["props"]["messages"][0]["text"], "question?");
        assert_eq!(chat_snapshot["props"]["messages"][1]["text"], "answer!");
        let converted_text = components.values().find(|c| c["type"] == "Text").unwrap();
        assert_eq!(converted_text["props"]["text"], "Ask two");

        // PNG export via the dedicated wrapper sets mode Png.
        let svg = artifact_create_impl(
            &state,
            &conv.id,
            ArtifactType::Svg,
            "Pic",
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>",
            Some("svg"),
        )
        .unwrap();
        let mut png_bytes = vec![0u8; 33];
        png_bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png_bytes[8..12].copy_from_slice(&13u32.to_be_bytes());
        png_bytes[12..16].copy_from_slice(b"IHDR");
        png_bytes[16..20].copy_from_slice(&1u32.to_be_bytes());
        png_bytes[20..24].copy_from_slice(&1u32.to_be_bytes());
        let png_b64 = format!(
            "data:image/png;base64,{}",
            BASE64_STANDARD.encode(&png_bytes)
        );
        let mut png_input = export_input(
            &conv.id,
            &svg.id,
            Some(&svg.version_id),
            &dir.join("pic.png").to_string_lossy(),
            ArtifactExportMode::Raw,
        );
        png_input.png_base64 = Some(png_b64);
        png_input.sources_format = ArtifactExportSourcesFormat::Json;
        let png_out = artifact_export_png_impl(&state, png_input).unwrap();
        assert_eq!(png_out.mode, ArtifactExportMode::Png);
        assert!(std::path::Path::new(&png_out.path).exists());

        // Error branches of execute_export_with_bindings.
        let mut missing_png = export_input(
            &conv.id,
            &svg.id,
            Some(&svg.version_id),
            &dir.join("empty.png").to_string_lossy(),
            ArtifactExportMode::Png,
        );
        missing_png.png_base64 = None;
        assert!(artifact_export_impl(&state, &missing_png)
            .unwrap_err()
            .message
            .contains("requires rendered pngBase64"));

        let mut bad_png = missing_png.clone();
        bad_png.png_base64 = Some("!!!not-base64!!!".into());
        bad_png.target_path = dir.join("bad.png").to_string_lossy().into_owned();
        assert!(artifact_export_impl(&state, &bad_png)
            .unwrap_err()
            .message
            .contains("base64 payload is invalid"));

        let mut pdf_mode = export_input(
            &conv.id,
            &md.id,
            Some(&md.version_id),
            &dir.join("nope.pdf").to_string_lossy(),
            ArtifactExportMode::Pdf,
        );
        pdf_mode.pdf_html = Some("<p>x</p>".into());
        assert!(artifact_export_impl(&state, &pdf_mode)
            .unwrap_err()
            .message
            .contains("artifact_export_pdf"));

        let html = artifact_create_impl(
            &state,
            &conv.id,
            ArtifactType::Html,
            "Page",
            "<!doctype html><html><body><h1>ok</h1></body></html>",
            Some("html"),
        )
        .unwrap();
        let raw_html_input = export_input(
            &conv.id,
            &html.id,
            Some(&html.version_id),
            &dir.join("raw.html").to_string_lossy(),
            ArtifactExportMode::Raw,
        );
        assert!(artifact_export_impl(&state, &raw_html_input)
            .unwrap_err()
            .message
            .contains("原始 HTML/SVG 导出未经安全净化"));
        let mut ack_html = raw_html_input.clone();
        ack_html.acknowledge_raw_untrusted = true;
        ack_html.target_path = dir.join("raw-ack.html").to_string_lossy().into_owned();
        assert!(artifact_export_impl(&state, &ack_html).is_ok());

        // PDF export preparation and finishing.
        let markdown_pdf = prepare_pdf_export(
            &state,
            &ArtifactExportInput {
                pdf_html: Some("<p>x</p>".into()),
                ..export_input(
                    &conv.id,
                    &md.id,
                    Some(&md.version_id),
                    &dir.join("md.pdf").to_string_lossy(),
                    ArtifactExportMode::Pdf,
                )
            },
        );
        assert_eq!(
            markdown_pdf.err().unwrap().message,
            "PDF 导出仅适用于组合页面作品"
        );

        let missing_html = prepare_pdf_export(
            &state,
            &export_input(
                &conv.id,
                &comp.id,
                Some(&comp.version_id),
                &dir.join("missing-html.pdf").to_string_lossy(),
                ArtifactExportMode::Pdf,
            ),
        );
        assert_eq!(
            missing_html.err().unwrap().message,
            "PDF 导出缺少待打印的页面内容"
        );
        let blank_html = prepare_pdf_export(
            &state,
            &ArtifactExportInput {
                pdf_html: Some("   ".into()),
                ..export_input(
                    &conv.id,
                    &comp.id,
                    Some(&comp.version_id),
                    &dir.join("blank-html.pdf").to_string_lossy(),
                    ArtifactExportMode::Pdf,
                )
            },
        );
        assert_eq!(
            blank_html.err().unwrap().message,
            "PDF 导出缺少待打印的页面内容"
        );

        let conflict_path = dir.join("conflict.pdf");
        std::fs::write(&conflict_path, b"existing").unwrap();
        let conflict = prepare_pdf_export(
            &state,
            &ArtifactExportInput {
                pdf_html: Some("<p>x</p>".into()),
                ..export_input(
                    &conv.id,
                    &comp.id,
                    Some(&comp.version_id),
                    &conflict_path.to_string_lossy(),
                    ArtifactExportMode::Pdf,
                )
            },
        );
        assert!(conflict.is_err());

        let mut pdf_input = ArtifactExportInput {
            pdf_html: Some("<p>print</p>".into()),
            ..export_input(
                &conv.id,
                &comp.id,
                Some(&comp.version_id),
                &dir.join("report.pdf").to_string_lossy(),
                ArtifactExportMode::Pdf,
            )
        };
        pdf_input.sources_format = ArtifactExportSourcesFormat::Markdown;
        let prepared = prepare_pdf_export(&state, &pdf_input).unwrap();
        assert_eq!(prepared.raw_html, "<p>print</p>");
        assert!(prepared.include_sources_markdown);
        assert!(!prepared.include_sources_json);
        let pdf_bytes = b"%PDF-1.4\n%%EOF\n\n".to_vec();
        let finished = finish_pdf_export(prepared, &pdf_input, pdf_bytes).unwrap();
        assert_eq!(finished.mode, ArtifactExportMode::Pdf);
        assert!(std::path::Path::new(&finished.path).exists());
        assert!(finished.sidecar_path.is_some());

        // Bound views manifest path plus JSON sidecar.
        let now = repo::now_ms();
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, domain, retrieved_at, provider_display_name, snippet, snippet_basis, supports_facts, created_at)
                 VALUES ('snap-pdf-1', 'manual', 'Report source', 'https://example.org/r', 'example.org', ?1, 'Exa', 'data', 'searchSnippet', 1, ?1)",
                [now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
                 VALUES (?1, ?2, ?3, 'snap-pdf-1', 'A1', 'manual', 0, 'verified', ?4)",
                rusqlite::params![repo::new_id(), comp.id, comp.version_id, now],
            )
            .unwrap();
        }
        let mut bound_pdf = pdf_input;
        bound_pdf.target_path = dir.join("report-bound.pdf").to_string_lossy().into_owned();
        bound_pdf.sources_format = ArtifactExportSourcesFormat::Json;
        let prepared_bound = prepare_pdf_export(&state, &bound_pdf).unwrap();
        assert_eq!(prepared_bound.bound_views.len(), 1);
        let finished_bound = finish_pdf_export(prepared_bound, &bound_pdf, b"%PDF-1.4\n%%EOF\n\n".to_vec()).unwrap();
        assert!(finished_bound.sidecar_path.is_some());

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_dialog_helpers_cover_sanitization_paths_and_errors() {
        assert_eq!(
            prepare_export_dialog_settings(Some("report.md"), Some(".MD")),
            ("md".to_owned(), "report.md".to_owned())
        );
        assert_eq!(
            prepare_export_dialog_settings(Some("notes"), Some("invalid!ext")),
            ("txt".to_owned(), "notes.txt".to_owned())
        );
        assert_eq!(
            prepare_export_dialog_settings(None, None),
            ("txt".to_owned(), "artifact.txt".to_owned())
        );

        let dir = test_export_dir("dialog-helpers");
        let missing = dir.join("missing.md");
        let selection = export_path_selection_from_picked(missing.clone()).unwrap();
        assert_eq!(selection.path, missing.to_string_lossy());
        assert!(!selection.overwrite_confirmed);
        let existing = dir.join("existing.md");
        std::fs::write(&existing, b"x").unwrap();
        let selection = export_path_selection_from_picked(existing.clone()).unwrap();
        assert!(selection.overwrite_confirmed);

        let file_path = picked_dialog_path_to_buf(tauri_plugin_dialog::FilePath::Path(existing.clone())).unwrap();
        assert_eq!(file_path, existing);
        let url_path = tauri_plugin_dialog::FilePath::Url(
            tauri::Url::parse("https://example.com/not-a-local-file").unwrap(),
        );
        assert!(picked_dialog_path_to_buf(url_path)
            .unwrap_err()
            .message
            .contains("无法读取所选路径"));

        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let invalid = std::path::PathBuf::from(std::ffi::OsString::from_wide(&[0xD800]));
            assert_eq!(
                export_path_selection_from_picked(invalid).unwrap_err().message,
                "所选路径包含无法识别的字符"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
