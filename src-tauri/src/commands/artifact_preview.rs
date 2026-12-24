//! Commands for the in-memory HTML Artifact preview channel.

use crate::artifact_preview;
use crate::contract::{AppResult, ArtifactPreviewRegistration, HtmlCaptureMetrics};

#[tauri::command]
pub fn artifact_preview_register(html: String, allow_network: Option<bool>) -> AppResult<ArtifactPreviewRegistration> {
    if allow_network.unwrap_or(false) {
        let id = artifact_preview::register_network(html)?;
        return Ok(ArtifactPreviewRegistration { url: artifact_preview::preview_url(&id), id });
    }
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

    #[test]
    fn public_preview_commands_register_release_and_measure_layout() {
        let registration = artifact_preview_register("<p>public preview</p>".into(), None).unwrap();
        assert!(registration.url.ends_with(&registration.id));
        artifact_preview_release(registration.id.clone());
        artifact_preview_release("missing-preview-id".into());

        // Overflowing width + tall content triggers tiling and reports a selector hint.
        let metrics = artifact_preview_measure(
            "<div style=\"width:900px;height:2500px\">wide</div>".into(),
            400,
            300,
            Some(1000),
        )
        .unwrap();
        assert_eq!(metrics.viewport_width, 400);
        assert_eq!(metrics.viewport_height, 300);
        assert_eq!(metrics.full_height, 2500);
        assert!(metrics.requires_tiling);
        assert_eq!(metrics.tile_count, 3);
        assert_eq!(metrics.overflow_rects.len(), 1);
        assert_eq!(metrics.overflow_rects[0].overflow_px, 500.0);
        assert_eq!(metrics.overflow_rects[0].right, 900.0);
        assert!(metrics.overflow_rects[0].selector.starts_with("div style"));

        // Omitted max height defaults to 4096; zero viewport dimensions clamp to 1.
        let defaults = artifact_preview_measure(
            "<span style=\"height:5000px\">tall</span>".into(),
            0,
            0,
            None,
        )
        .unwrap();
        assert_eq!(defaults.viewport_width, 1);
        assert_eq!(defaults.viewport_height, 1);
        assert_eq!(defaults.full_height, 5000);
        assert!(defaults.requires_tiling);
        assert_eq!(defaults.tile_count, 2);
        assert!(defaults.overflow_rects.is_empty());

        let plain = artifact_preview_measure("<p>plain</p>".into(), 800, 600, Some(2000)).unwrap();
        assert_eq!(plain.full_height, 600);
        assert!(!plain.requires_tiling);
        assert_eq!(plain.tile_count, 1);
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
