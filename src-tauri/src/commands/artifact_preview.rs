//! Commands for the in-memory HTML Artifact preview channel.

use crate::artifact_preview;
use crate::contract::{AppResult, ArtifactPreviewRegistration};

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
