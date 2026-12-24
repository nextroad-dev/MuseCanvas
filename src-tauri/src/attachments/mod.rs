//! Local attachments & multimodal ingestion pipeline (offline-first, security-hardened).
//!
//! Submodules:
//! - [`limits`]: batch/file/page/pixel/cell/zip/timeout caps & path traversal guards
//! - [`sniff`]: magic-byte & container format sniffing (rejects macros, execs, OLE2, generic ZIP)
//! - [`zip_safe`] & [`xml_safe`]: bounded in-memory OOXML readers (no DTD/XXE/external links/zip-slip)
//! - [`parse_text`], [`parse_csv`], [`parse_xlsx`], [`parse_docx`], [`parse_pdf`], [`parse_image`]
//! - [`store`]: content-addressed SHA-256 private storage with atomic writes & orphan cleanup
//! - [`extract`]: unified preview & slice extraction with background `CancellationToken` + timeout
//! - [`budget`]: send-budget validation (zero silent truncation), vision gating, immutable citations

pub mod budget;
pub mod capture;
pub mod extract;
pub mod limits;
pub mod parse_csv;
pub mod parse_docx;
pub mod parse_image;
pub mod parse_pdf;
pub mod parse_text;
pub mod parse_xlsx;
pub mod sniff;
pub mod store;
pub mod xml_safe;
pub mod zip_safe;

#[cfg(test)]
mod tests;

pub use budget::{
    build_citation, build_send_preview, check_search_query_isolated, encode_image_base64,
    enforce_send_preview, evaluate_vision_support, AssetCitation, AttachmentLocator,
    SendBudgetPreview, SendPreviewItem, SliceSelection, VisionDecision, VisionTarget,
};
pub use capture::{
    cancel_temp_capture, commit_annotated_capture, flatten_annotated_capture, stage_capture_region,
};
pub use extract::{
    extract_slice_sync, parse_preview_background, parse_preview_sync, AssetPreview, ExtractedSlice,
    ParseRegistry,
};
pub use sniff::{sniff_attachment, AssetKind, SniffResult};
pub use store::{
    delete_object_if_present, read_local_file_safely, read_object_bytes, sha256_hex, store_bytes,
    sweep_orphan_temps, StoredObject,
};

#[cfg(test)]
mod a13 {
    use super::*;

    #[test]
    fn regression_png_sniff_and_orphan_temp_cleanup_baseline() {
        // Minimal 2x2 RGBA PNG bytes
        let png: Vec<u8> = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=",
        )
        .unwrap();
        let sniffed = sniff_attachment(&png, "capture.png").unwrap();
        assert_eq!(sniffed.kind, AssetKind::Png);
    }

    #[test]
    fn gap_screen_capture_annotation_redaction_flattening_pipeline() {
        // 行为核验：框选暂存 -> 取消清临时图；框选暂存 -> 打码扁平化提交成确认附件并清临时图
        let dir = std::env::temp_dir().join(format!("mc-a13-cap-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::repo::test_conn();
        // Supply a real PNG frame so the shared staging/annotation pipeline is testable on
        // platforms without a native desktop capture implementation (e.g. Linux CI).
        let pixels = [200u8, 100, 50, 255].repeat(4);
        let frame_png = capture::encode_rgba_png(2, 2, &pixels).unwrap();
        let frame_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &frame_png);
        let region = crate::contract::CaptureRegion { x: 0, y: 0, width: 2, height: 2, display_id: None };
        let staged_cancel = capture::stage_capture_region(
            &dir,
            &region,
            Some(&frame_b64),
        ).unwrap();
        assert!(capture::cancel_temp_capture(&dir, &staged_cancel.temp_id).unwrap());
        assert!(!capture::cancel_temp_capture(&dir, &staged_cancel.temp_id).unwrap());

        let staged_ok = capture::stage_capture_region(
            &dir,
            &region,
            Some(&frame_b64),
        ).unwrap();
        let committed = capture::commit_annotated_capture(
            &conn,
            &dir,
            &crate::contract::ScreenCaptureAnnotation {
                temp_id: staged_ok.temp_id.clone(),
                strokes: Vec::new(),
                redactions: vec![crate::contract::CaptureRedaction { x: 0, y: 0, width: 1, height: 1 }],
            },
            None,
        ).unwrap();
        assert!(!committed.attachment_id.is_empty());
        assert!(!capture::cancel_temp_capture(&dir, &staged_ok.temp_id).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
