//! Bounded, read-only model views of imported output; never an implicit project dump.

use crate::contract::{AppError, AppResult, ArtifactDocument};
use crate::webapp;
use serde_json::json;
use std::path::Path;

const FILE_PAGE_SIZE: usize = 100;
const MAX_TEXT_BYTES: usize = 64 * 1024;

pub(super) fn read(
    data_dir: &Path,
    document: &ArtifactDocument,
    path: Option<&str>,
    file_offset: Option<usize>,
) -> AppResult<String> {
    let manifest = webapp::parse_manifest(&document.content)?;
    let mut result = json!({
        "artifactId": document.id,
        "versionId": document.version_id,
        "versionNumber": document.version_number,
        "payloadKind": manifest.payload_kind,
        "readOnly": true,
        "entryPoint": manifest.entry_point,
        "treeHash": manifest.tree_hash,
        "fileCount": manifest.files.len(),
        "totalBytes": manifest.total_bytes(),
        "notice": "Imported build output, not the original source project. Generic artifact writes are not supported; the user must confirm a new directory import to replace files."
    });
    if let Some(path) = path {
        if file_offset.is_some() {
            return Err(AppError::invalid("path and fileOffset cannot be combined"));
        }
        webapp::manifest::validate_path(path)?;
        let file = manifest
            .files
            .iter()
            .find(|file| file.path == path)
            .ok_or_else(|| AppError::not_found("file is not in this webapp version"))?;
        let bytes = webapp::read_file(data_dir, &manifest, path)?;
        let (text, truncated) = if file.text {
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| AppError::invalid("webapp file is not UTF-8 text"))?;
            let mut end = text.len().min(MAX_TEXT_BYTES);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            (Some(&text[..end]), end < bytes.len())
        } else {
            (None, false)
        };
        result["file"] = json!({
            "path": file.path,
            "sha256": file.sha256,
            "mimeType": file.mime_type,
            "sizeBytes": file.size_bytes,
            "text": text,
            "truncated": truncated
        });
    } else {
        let offset = file_offset.unwrap_or(0);
        if offset > manifest.files.len() {
            return Err(AppError::invalid("fileOffset exceeds the webapp file count"));
        }
        let end = offset
            .saturating_add(FILE_PAGE_SIZE)
            .min(manifest.files.len());
        result["files"] = json!(&manifest.files[offset..end]);
        result["fileOffset"] = json!(offset);
        result["nextFileOffset"] = json!((end < manifest.files.len()).then_some(end));
        result["readFile"] = json!({
            "tool": "artifact.read",
            "artifactId": document.id,
            "versionId": document.version_id,
            "path": "<one exact path from files>"
        });
    }
    Ok(serde_json::to_string(&result)?)
}
