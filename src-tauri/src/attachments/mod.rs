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
pub use extract::{
    extract_slice_sync, parse_preview_background, parse_preview_sync, AssetPreview, ExtractedSlice,
    ParseRegistry,
};
pub use sniff::{sniff_attachment, AssetKind, SniffResult};
pub use store::{
    delete_object_if_present, read_local_file_safely, read_object_bytes, sha256_hex, store_bytes,
    sweep_orphan_temps, StoredObject,
};
