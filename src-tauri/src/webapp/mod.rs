//! Frozen imported-dist manifests and content-addressed, application-owned files.

pub mod import;
pub mod manifest;
pub mod preview;
pub mod store;

pub use import::{scan_directory, PreparedImport};
pub use manifest::{parse_manifest, WebAppFile, WebAppManifest};
pub use store::{export_snapshot, load_preview_files, persist_prepared, read_blob, read_file};

pub const MAX_FILES: usize = 2_000;
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

#[cfg(test)]
mod persistence_tests;
