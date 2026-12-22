//! Commands for the in-memory HTML Artifact preview channel.

use crate::artifact_preview;
use crate::contract::{AppResult, ArtifactPreviewRegistration, HtmlCaptureMetrics};

#[tauri::command]
pub fn artifact_preview_register(html: String) -> AppResult<ArtifactPreviewRegistration> {
    artifact_preview_register_impl(html)
}

fn artifact_preview_register_impl(html: String) -> AppResult<ArtifactPreviewRegistration> {
    let id = artifact_preview::register(html)?;
    Ok(ArtifactPreviewRegistration {
        url: artifact_preview::preview_url(&id),
        id,
    })
}

#[tauri::command]
pub fn artifact_preview_release(id: String) {
    artifact_preview_release_impl(&id);
}

fn artifact_preview_release_impl(id: &str) {
    artifact_preview::release(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ErrorKind;

    #[test]
    fn register_and_release_preview_commands() {
        let registration = artifact_preview_register_impl("<p>hello preview</p>".into()).unwrap();
        assert!(!registration.id.is_empty());
        assert_eq!(
            registration.url,
            artifact_preview::preview_url(&registration.id)
        );
        assert!(registration.url.ends_with(&registration.id));

        artifact_preview_release_impl(&registration.id);
        // Releasing an unknown id is a safe no-op.
        artifact_preview_release_impl("missing-preview-id");

        assert_eq!(
            artifact_preview_register_impl("   ".into()).unwrap_err().kind,
            ErrorKind::Invalid
        );
    }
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
