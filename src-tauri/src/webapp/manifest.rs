use super::{MAX_FILES, MAX_FILE_BYTES, MAX_MANIFEST_BYTES, MAX_TOTAL_BYTES};
use crate::backup::archive::validate_archive_rel_path;
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebAppManifest {
    pub format_version: u32,
    pub payload_kind: String,
    pub entry_point: String,
    pub tree_hash: String,
    pub files: Vec<WebAppFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebAppFile {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub mime_type: String,
    pub text: bool,
}

impl WebAppManifest {
    pub fn total_bytes(&self) -> u64 {
        self.files
            .iter()
            .fold(0u64, |total, file| total.saturating_add(file.size_bytes))
    }

    pub fn to_content(&self) -> AppResult<String> {
        validate_manifest(self)?;
        Ok(serde_json::to_string(self)?)
    }
}

pub fn parse_manifest(content: &str) -> AppResult<WebAppManifest> {
    if content.len() > MAX_MANIFEST_BYTES {
        return Err(AppError::invalid("webapp manifest exceeds 2 MiB limit"));
    }
    let manifest: WebAppManifest = serde_json::from_str(content)
        .map_err(|e| AppError::invalid(format!("invalid webapp manifest: {e}")))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// A tree digest is deliberately not the SHA-256 of `ArtifactDocument.content`.
/// Domain separation and a deterministic tuple bind entry, ordered paths, metadata,
/// and byte digests without depending on JSON whitespace in the version payload.
pub fn compute_tree_hash(entry_point: &str, files: &[WebAppFile]) -> AppResult<String> {
    let mut hash = Sha256::new();
    hash.update(b"MuseCanvas.webapp.tree.v1\0");
    hash.update(serde_json::to_vec(&(entry_point, files))?);
    Ok(format!("{:x}", hash.finalize()))
}

pub fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn validate_path(path: &str) -> AppResult<()> {
    validate_archive_rel_path(path)?;
    // Such filenames cannot be addressed unambiguously by the preview protocol.
    if path.contains(['%', '#']) {
        return Err(AppError::invalid("webapp paths cannot contain % or #"));
    }
    if path.chars().any(|c| {
        matches!(c,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                | '\u{2215}' | '\u{2044}' | '\u{ff0f}' | '\u{ff3c}'
        )
    }) {
        return Err(AppError::invalid(
            "webapp paths cannot contain bidirectional controls or ambiguous separators",
        ));
    }
    for segment in path.split('/') {
        let stem = segment.split('.').next().unwrap_or("").to_ascii_uppercase();
        if stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| matches!(suffix, "\u{b9}" | "\u{b2}" | "\u{b3}"))
        {
            return Err(AppError::invalid(
                "webapp paths cannot use Windows device names",
            ));
        }
    }
    Ok(())
}

/// Canonical MIME is owned by the application, never trusted from imported JSON.
/// Unknown suffixes remain downloadable binary data rather than sniffed HTML/JS.
pub fn mime_for_path(path: &str) -> (&'static str, bool) {
    let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => ("text/html", true),
        "css" => ("text/css", true),
        "js" | "mjs" | "cjs" => ("text/javascript", true),
        "json" | "map" => ("application/json", true),
        "webmanifest" => ("application/manifest+json", true),
        "txt" => ("text/plain", true),
        "csv" => ("text/csv", true),
        "xml" => ("application/xml", true),
        "svg" => ("image/svg+xml", true),
        "png" => ("image/png", false),
        "jpg" | "jpeg" => ("image/jpeg", false),
        "gif" => ("image/gif", false),
        "webp" => ("image/webp", false),
        "avif" => ("image/avif", false),
        "ico" => ("image/x-icon", false),
        "woff" => ("font/woff", false),
        "woff2" => ("font/woff2", false),
        "ttf" => ("font/ttf", false),
        "otf" => ("font/otf", false),
        "wasm" => ("application/wasm", false),
        "mp3" => ("audio/mpeg", false),
        "ogg" => ("audio/ogg", false),
        "wav" => ("audio/wav", false),
        "mp4" => ("video/mp4", false),
        "webm" => ("video/webm", false),
        "pdf" => ("application/pdf", false),
        _ => ("application/octet-stream", false),
    }
}

pub fn validate_manifest(manifest: &WebAppManifest) -> AppResult<()> {
    if manifest.format_version != 1 || manifest.payload_kind != "importedDist" {
        return Err(AppError::invalid(
            "unsupported webapp manifest format or payloadKind",
        ));
    }
    if manifest.entry_point != "index.html" {
        return Err(AppError::invalid("M1 webapp entryPoint must be index.html"));
    }
    if manifest.files.is_empty() || manifest.files.len() > MAX_FILES {
        return Err(AppError::invalid("webapp must contain 1..=2000 files"));
    }
    if !is_sha256(&manifest.tree_hash) {
        return Err(AppError::invalid(
            "webapp treeHash must be lowercase SHA-256",
        ));
    }
    let mut previous: Option<&str> = None;
    let mut portable_paths = BTreeSet::new();
    let mut directory_spellings = BTreeMap::new();
    let mut digest_sizes = BTreeMap::new();
    let mut total = 0u64;
    for file in &manifest.files {
        validate_path(&file.path)?;
        if super::import::is_excluded_path(&file.path) {
            return Err(AppError::invalid("webapp manifests cannot include credentials, dependencies, VCS metadata or source maps"));
        }
        if previous.is_some_and(|path| path >= file.path.as_str()) {
            return Err(AppError::invalid(
                "webapp files must be strictly path-sorted and unique",
            ));
        }
        previous = Some(&file.path);
        if !portable_paths.insert(file.path.to_lowercase()) {
            return Err(AppError::invalid(
                "webapp has a cross-platform case-colliding path",
            ));
        }
        for (offset, _) in file.path.match_indices('/') {
            let prefix = &file.path[..offset];
            if directory_spellings
                .insert(prefix.to_lowercase(), prefix)
                .is_some_and(|previous| previous != prefix)
            {
                return Err(AppError::invalid(
                    "webapp has cross-platform case-colliding directory names",
                ));
            }
        }
        if !is_sha256(&file.sha256) {
            return Err(AppError::invalid(
                "webapp file sha256 must be lowercase SHA-256",
            ));
        }
        if digest_sizes
            .insert(&file.sha256, file.size_bytes)
            .is_some_and(|size| size != file.size_bytes)
        {
            return Err(AppError::invalid(
                "webapp digest has inconsistent byte sizes",
            ));
        }
        if file.size_bytes > MAX_FILE_BYTES {
            return Err(AppError::invalid("webapp file exceeds 20 MiB limit"));
        }
        total = total
            .checked_add(file.size_bytes)
            .filter(|size| *size <= MAX_TOTAL_BYTES)
            .ok_or_else(|| AppError::invalid("webapp exceeds 100 MiB total limit"))?;
        let (mime, text) = mime_for_path(&file.path);
        if file.mime_type != mime || file.text != text {
            return Err(AppError::invalid(format!(
                "noncanonical webapp MIME/text metadata: {}",
                file.path
            )));
        }
    }
    for path in &portable_paths {
        for (offset, _) in path.match_indices('/') {
            if portable_paths.contains(&path[..offset]) {
                return Err(AppError::invalid(
                    "webapp file conflicts with a directory path",
                ));
            }
        }
    }
    if !manifest
        .files
        .iter()
        .any(|file| file.path == manifest.entry_point)
    {
        return Err(AppError::invalid("webapp is missing index.html"));
    }
    if compute_tree_hash(&manifest.entry_point, &manifest.files)? != manifest.tree_hash {
        return Err(AppError::invalid("webapp treeHash verification failed"));
    }
    if serde_json::to_vec(manifest)?.len() > MAX_MANIFEST_BYTES {
        return Err(AppError::invalid("webapp manifest exceeds 2 MiB limit"));
    }
    Ok(())
}
