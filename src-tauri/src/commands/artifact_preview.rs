//! Commands for the in-memory HTML Artifact preview channel.

use crate::artifact_preview;
use crate::contract::{AppResult, ArtifactPreviewRegistration, HtmlCaptureMetrics};

#[tauri::command]
pub fn artifact_preview_register(html: String) -> AppResult<ArtifactPreviewRegistration> {
    let id = artifact_preview::register(html)?;
    Ok(ArtifactPreviewRegistration {
        url: artifact_preview::preview_url(&id),
        id,
    })
}

#[tauri::command]
pub fn artifact_preview_release(id: String) {
    artifact_preview::release(&id);
}

#[tauri::command]
pub fn artifact_preview_measure(
    html: String,
    viewport_width: u32,
    viewport_height: u32,
    max_single_height: Option<u32>,
) -> AppResult<HtmlCaptureMetrics> {
    Ok(artifact_preview::measure_html_layout(
        &html,
        viewport_width,
        viewport_height,
        max_single_height.unwrap_or(4096),
    ))
}
