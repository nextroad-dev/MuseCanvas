//! Export formatters for all 6 Artifact types plus PNG validation and source attribution sidecars.

use crate::contract::{AppError, AppResult, ArtifactDocument, ArtifactType};
use serde_json::{json, Value};

pub const MAX_PNG_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_PNG_DIMENSION: u32 = 8192;
pub const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const PDF_MAGIC: &[u8; 5] = b"%PDF-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceAttributionEntry {
    pub local_label: String,
    pub source_id: String,
    pub title: String,
    pub domain: Option<String>,
    pub safe_url: Option<String>,
    pub published_at: Option<String>,
    pub retrieved_at: i64,
    pub provider_name: Option<String>,
    pub snippet_basis: String,
    pub locator_summary: Option<String>,
    pub missing_attachment: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedPng {
    pub width: u32,
    pub height: u32,
}

/// Returns the canonical file extension (without leading dot) for a raw Artifact export.
pub fn raw_extension(artifact_type: ArtifactType, language: Option<&str>) -> &'static str {
    match artifact_type {
        ArtifactType::Markdown => "md",
        ArtifactType::Html => "html",
        ArtifactType::Svg => "svg",
        ArtifactType::Chart | ArtifactType::Composition | ArtifactType::Slides => "json",
        ArtifactType::Image => "png",
        ArtifactType::Sheet => "csv",
        ArtifactType::Code => language_extension(language),
        ArtifactType::Custom(_) => "json",
    }
}

pub fn language_extension(language: Option<&str>) -> &'static str {
    let Some(raw) = language else {
        return "txt";
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "ts" | "typescript" => "ts",
        "tsx" => "tsx",
        "js" | "javascript" | "mjs" | "cjs" => "js",
        "jsx" => "jsx",
        "py" | "python" => "py",
        "rs" | "rust" => "rs",
        "sql" => "sql",
        "json" => "json",
        "md" | "markdown" => "md",
        "html" | "htm" => "html",
        "css" => "css",
        "svg" => "svg",
        "xml" => "xml",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" | "zsh" => "sh",
        "ps1" | "powershell" => "ps1",
        "go" | "golang" => "go",
        "java" => "java",
        "kt" | "kotlin" => "kt",
        "c" => "c",
        "cpp" | "cc" | "cxx" | "c++" => "cpp",
        "h" | "hpp" => "h",
        "cs" | "csharp" => "cs",
        "rb" | "ruby" => "rb",
        "php" => "php",
        "swift" => "swift",
        "csv" => "csv",
        _ => "txt",
    }
}

/// Formats a raw Markdown export with readable offline footnotes when sources exist.
/// Uses `external_footnotes` when provided by S4's citation engine, or builds them from `sources`.
pub fn format_markdown_export(
    doc: &ArtifactDocument,
    external_footnotes: Option<&str>,
    sources: &[SourceAttributionEntry],
) -> String {
    let mut out = doc.content.clone();
    if let Some(footnotes) = external_footnotes.filter(|s| !s.trim().is_empty()) {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(footnotes.trim_end());
        out.push('\n');
        return out;
    }
    if !sources.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("\n---\n\n## 来源与引用\n\n");
        for src in sources {
            let mut meta = Vec::new();
            if let Some(domain) = src.domain.as_deref().filter(|s| !s.is_empty()) {
                meta.push(domain.to_owned());
            }
            if let Some(provider) = src.provider_name.as_deref().filter(|s| !s.is_empty()) {
                meta.push(format!("检索服务：{provider}"));
            }
            if let Some(published) = src.published_at.as_deref().filter(|s| !s.is_empty()) {
                meta.push(format!("发布时间：{published}"));
            } else {
                meta.push("发布时间：未知".to_owned());
            }
            if let Some(locator) = src.locator_summary.as_deref().filter(|s| !s.is_empty()) {
                meta.push(locator.to_owned());
            }
            meta.push(src.snippet_basis.clone());
            if src.missing_attachment {
                meta.push("本地附件已移除或缺失".to_owned());
            }
            let url_part = src
                .safe_url
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|u| format!(" <{u}>"))
                .unwrap_or_default();
            out.push_str(&format!(
                "[^{}] {}{}（{}）\n",
                src.local_label,
                src.title,
                url_part,
                meta.join(" · ")
            ));
        }
    }
    out
}

/// Formats a `chart` or `composition` JSON export including metadata and permitted source list.
/// Always emits top-level `sources` as a JSON array (flattening S4's manifest object if supplied).
pub fn format_structured_json_export(
    doc: &ArtifactDocument,
    sources_manifest: Option<Value>,
    sources: &[SourceAttributionEntry],
) -> AppResult<String> {
    let spec: Value = serde_json::from_str(&doc.content)
        .map_err(|err| AppError::invalid(format!("artifact JSON cannot be exported: {err}")))?;
    if doc.r#type == crate::contract::ArtifactType::Composition && spec["schemaVersion"]==2 {
        let mut exported:Value=serde_json::from_str(&crate::artifact_spec::composer::visible(&doc.content)?)?;
        if let Some(pool)=exported["components"].as_object_mut(){
            for c in pool.values_mut(){
                if c["type"]=="Chat"{
                    c["type"]="Text".into();
                    c["props"]=json!({"text":c["props"]["title"]});
                }
            }
        }
        return Ok(serde_json::to_string_pretty(&json!({
            "exportFormat":"musecanvas.artifact.v2",
            "artifact":{"type":"composition","title":doc.title,"versionNumber":doc.version_number},
            "spec":exported,"sources":normalize_manifest_fields(sources_manifest,sources).0
        }))?);
    }
    let (source_list, unverified_labels, attribution_note) =
        normalize_manifest_fields(sources_manifest, sources);
    let mut envelope = json!({
        "exportFormat": "musecanvas.artifact.v1",
        "artifact": {
            "id": doc.id,
            "conversationId": doc.conversation_id,
            "type": doc.r#type,
            "title": doc.title,
            "versionId": doc.version_id,
            "versionNumber": doc.version_number,
            "parentVersionId": doc.parent_version_id,
            "revertedFromVersionId": doc.reverted_from_version_id,
            "sha256": doc.sha256,
            "changeSummary": doc.change_summary,
            "createdAt": doc.created_at,
        },
        "spec": spec,
        "sources": source_list,
    });
    if let Some(obj) = envelope.as_object_mut() {
        if let Some(labels) = unverified_labels {
            obj.insert("unverifiedLabels".to_owned(), labels);
        }
        if let Some(note) = attribution_note {
            obj.insert("attributionNote".to_owned(), note);
        }
    }
    Ok(serde_json::to_string_pretty(&envelope)?)
}

fn normalize_manifest_fields(
    sources_manifest: Option<Value>,
    sources: &[SourceAttributionEntry],
) -> (Value, Option<Value>, Option<Value>) {
    match sources_manifest {
        Some(Value::Array(arr)) => (Value::Array(arr), None, None),
        Some(Value::Object(mut map)) => {
            let list = map
                .remove("sources")
                .filter(Value::is_array)
                .unwrap_or_else(|| default_source_array(sources));
            let unverified = map.remove("unverifiedLabels");
            let note = map.remove("attributionNote");
            (list, unverified, note)
        }
        _ => (default_source_array(sources), None, None),
    }
}

fn default_source_array(sources: &[SourceAttributionEntry]) -> Value {
    Value::Array(
        sources
            .iter()
            .map(|src| {
                json!({
                    "localLabel": src.local_label,
                    "sourceId": src.source_id,
                    "title": src.title,
                    "domain": src.domain,
                    "safeUrl": src.safe_url,
                    "publishedAt": src.published_at,
                    "retrievedAt": src.retrieved_at,
                    "providerName": src.provider_name,
                    "snippetBasis": src.snippet_basis,
                    "locatorSummary": src.locator_summary,
                    "missingAttachment": src.missing_attachment,
                })
            })
            .collect(),
    )
}

/// Formats a standalone attribution Markdown document suitable as a sidecar for PNG/raw exports.
pub fn format_attribution_markdown(
    doc: &ArtifactDocument,
    sources: &[SourceAttributionEntry],
    mode_label: &str,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}（v{}）来源说明\n\n", doc.title, doc.version_number));
    out.push_str(&format!(
        "- 导出模式：{mode_label}\n- 作品类型：{}\n- 内容 SHA-256：`{}`\n",
        doc.r#type.as_str(),
        doc.sha256
    ));
    if let Some(reverted) = doc.reverted_from_version_id.as_deref() {
        out.push_str(&format!("- 恢复来源版本 ID：`{reverted}`\n"));
    }
    out.push('\n');
    if sources.is_empty() {
        out.push_str("此版本暂无已绑定的外部或附件来源。\n");
        return out;
    }
    out.push_str("## 已绑定来源\n\n");
    for src in sources {
        out.push_str(&format!("- **[{}]** {}", src.local_label, src.title));
        if let Some(url) = src.safe_url.as_deref().filter(|s| !s.is_empty()) {
            out.push_str(&format!(" — {url}"));
        }
        out.push('\n');
        let mut details = vec![format!("依据：{}", src.snippet_basis)];
        if let Some(provider) = src.provider_name.as_deref().filter(|s| !s.is_empty()) {
            details.push(format!("服务商：{provider}"));
        }
        if let Some(published) = src.published_at.as_deref().filter(|s| !s.is_empty()) {
            details.push(format!("发布：{published}"));
        } else {
            details.push("发布：未知".to_owned());
        }
        if let Some(locator) = src.locator_summary.as_deref().filter(|s| !s.is_empty()) {
            details.push(format!("位置：{locator}"));
        }
        if src.missing_attachment {
            details.push("提示：本地附件已删除或不可用".to_owned());
        }
        out.push_str(&format!("  - {}\n", details.join(" | ")));
    }
    out
}

/// Formats a standalone JSON source manifest sidecar with consistent top-level `sources` array.
pub fn format_source_manifest_json(
    doc: &ArtifactDocument,
    sources_manifest: Option<Value>,
    sources: &[SourceAttributionEntry],
) -> AppResult<String> {
    let (entries, unverified_labels, attribution_note) =
        normalize_manifest_fields(sources_manifest, sources);
    let mut payload = json!({
        "manifestFormat": "musecanvas.sources.v1",
        "artifactId": doc.id,
        "versionId": doc.version_id,
        "versionNumber": doc.version_number,
        "contentSha256": doc.sha256,
        "sources": entries,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(labels) = unverified_labels {
            obj.insert("unverifiedLabels".to_owned(), labels);
        }
        if let Some(note) = attribution_note {
            obj.insert("attributionNote".to_owned(), note);
        }
    }
    Ok(serde_json::to_string_pretty(&payload)?)
}

/// Validates raw PNG bytes (signature, IHDR chunk, dimensions, and size cap).
pub fn validate_png_bytes(bytes: &[u8]) -> AppResult<ValidatedPng> {
    if bytes.is_empty() {
        return Err(AppError::invalid("PNG payload cannot be empty"));
    }
    if bytes.len() > MAX_PNG_BYTES {
        return Err(AppError::invalid("PNG payload exceeds 20 MiB limit"));
    }
    if bytes.len() < 33 || &bytes[..8] != PNG_MAGIC {
        return Err(AppError::invalid("invalid PNG header signature"));
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return Err(AppError::invalid("invalid PNG IHDR chunk"));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return Err(AppError::invalid("PNG dimensions must be positive"));
    }
    if width > MAX_PNG_DIMENSION || height > MAX_PNG_DIMENSION {
        return Err(AppError::invalid(format!(
            "PNG dimensions exceed maximum {MAX_PNG_DIMENSION}x{MAX_PNG_DIMENSION}"
        )));
    }
    Ok(ValidatedPng { width, height })
}

/// Validates raw PDF bytes (non-empty, size cap, `%PDF-` header, and `%%EOF` marker).
pub fn validate_pdf_bytes(bytes: &[u8]) -> AppResult<()> {
    if bytes.is_empty() {
        return Err(AppError::invalid("PDF payload cannot be empty"));
    }
    if bytes.len() > MAX_PDF_BYTES {
        return Err(AppError::invalid("PDF payload exceeds 50 MiB limit"));
    }
    if bytes.len() < 16 || !bytes.starts_with(PDF_MAGIC) {
        return Err(AppError::invalid("invalid PDF header signature"));
    }
    let tail_start = bytes.len().saturating_sub(1024);
    let tail = &bytes[tail_start..];
    if !tail.windows(5).any(|w| w == b"%%EOF") {
        return Err(AppError::invalid("PDF payload is truncated (missing %%EOF)"));
    }
    Ok(())
}
