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
        ArtifactType::Custom(_) | ArtifactType::WebApp => "json",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ArtifactDocument, ArtifactType};

    fn doc(artifact_type: ArtifactType, content: &str) -> ArtifactDocument {
        ArtifactDocument {
            id: "a1".into(),
            conversation_id: "c1".into(),
            r#type: artifact_type,
            title: "标题".into(),
            version_id: "v1".into(),
            version_number: 2,
            parent_version_id: Some("v0".into()),
            source: "agent".into(),
            message_id: None,
            language: Some("rust".into()),
            content: content.into(),
            sha256: "abc".into(),
            change_summary: None,
            reverted_from_version_id: Some("vr".into()),
            created_at: 1,
        }
    }

    fn source(label: &str) -> SourceAttributionEntry {
        SourceAttributionEntry {
            local_label: label.into(),
            source_id: "s1".into(),
            title: "来源标题".into(),
            domain: Some("example.org".into()),
            safe_url: Some("https://example.org/x".into()),
            published_at: Some("2026-01-02".into()),
            retrieved_at: 1,
            provider_name: Some("Exa".into()),
            snippet_basis: "根据搜索摘要".into(),
            locator_summary: Some("第 2 行".into()),
            missing_attachment: false,
        }
    }

    fn minimal_png_with(width: u32, height: u32, ihdr_tag: [u8; 4], ihdr_len: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 33];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[8..12].copy_from_slice(&ihdr_len.to_be_bytes());
        bytes[12..16].copy_from_slice(&ihdr_tag);
        bytes[16..20].copy_from_slice(&width.to_be_bytes());
        bytes[20..24].copy_from_slice(&height.to_be_bytes());
        bytes
    }

    #[test]
    fn extensions_cover_all_types_and_language_aliases() {
        assert_eq!(raw_extension(ArtifactType::Markdown, None), "md");
        assert_eq!(raw_extension(ArtifactType::Html, None), "html");
        assert_eq!(raw_extension(ArtifactType::Svg, None), "svg");
        assert_eq!(raw_extension(ArtifactType::Chart, None), "json");
        assert_eq!(raw_extension(ArtifactType::Composition, None), "json");
        assert_eq!(raw_extension(ArtifactType::Code, None), "txt");
        assert_eq!(raw_extension(ArtifactType::Code, Some(" TS ")), "ts");

        let expectations = [
            ("ts", "ts"),
            ("typescript", "ts"),
            ("tsx", "tsx"),
            ("js", "js"),
            ("javascript", "js"),
            ("mjs", "js"),
            ("cjs", "js"),
            ("jsx", "jsx"),
            ("py", "py"),
            ("python", "py"),
            ("rs", "rs"),
            ("rust", "rs"),
            ("sql", "sql"),
            ("json", "json"),
            ("md", "md"),
            ("markdown", "md"),
            ("html", "html"),
            ("htm", "html"),
            ("css", "css"),
            ("svg", "svg"),
            ("xml", "xml"),
            ("yaml", "yaml"),
            ("yml", "yaml"),
            ("toml", "toml"),
            ("sh", "sh"),
            ("bash", "sh"),
            ("zsh", "sh"),
            ("ps1", "ps1"),
            ("powershell", "ps1"),
            ("go", "go"),
            ("golang", "go"),
            ("java", "java"),
            ("kt", "kt"),
            ("kotlin", "kt"),
            ("c", "c"),
            ("cpp", "cpp"),
            ("cc", "cpp"),
            ("cxx", "cpp"),
            ("c++", "cpp"),
            ("h", "h"),
            ("hpp", "h"),
            ("cs", "cs"),
            ("csharp", "cs"),
            ("rb", "rb"),
            ("ruby", "rb"),
            ("php", "php"),
            ("swift", "swift"),
            ("csv", "csv"),
            ("unknown-lang", "txt"),
        ];
        for (input, expected) in expectations {
            assert_eq!(language_extension(Some(input)), expected, "lang {input}");
        }
        assert_eq!(language_extension(None), "txt");
        assert_eq!(language_extension(Some("   ")), "txt");
    }

    #[test]
    fn markdown_export_handles_external_footnotes_sources_and_missing_attachments() {
        let d = doc(ArtifactType::Markdown, "正文无换行");
        let external = format_markdown_export(&d, Some("脚注一\n脚注二  \n"), &[]);
        assert_eq!(external, "正文无换行\n\n脚注一\n脚注二\n");

        let with_newline = doc(ArtifactType::Markdown, "正文\n");
        assert_eq!(
            format_markdown_export(&with_newline, Some("  脚注  "), &[]),
            "正文\n\n  脚注\n"
        );
        // Whitespace-only external footnotes fall through to sources.
        assert_eq!(format_markdown_export(&d, Some("   "), &[]), "正文无换行");
        assert_eq!(format_markdown_export(&d, None, &[]), "正文无换行");

        let mut rich = source("A1");
        rich.locator_summary = Some("第 3 页".into());
        rich.missing_attachment = true;
        let mut minimal = source("F1");
        minimal.domain = None;
        minimal.provider_name = None;
        minimal.published_at = None;
        minimal.locator_summary = None;
        minimal.safe_url = None;
        minimal.missing_attachment = false;
        let out = format_markdown_export(&d, None, &[rich, minimal]);
        assert!(out.contains("[^A1] 来源标题 <https://example.org/x>"));
        assert!(out.contains("本地附件已移除或缺失"));
        assert!(out.contains("第 3 页"));
        assert!(out.contains("发布时间：未知"));
        assert!(out.contains("[^F1] 来源标题（"));
        // Content already ending with a newline does not get an extra blank line before separator.
        let with_nl = format_markdown_export(&with_newline, None, &[source("B2")]);
        assert!(with_nl.starts_with("正文\n\n---\n\n## 来源与引用"));
    }
    #[test]
    fn attribution_markdown_covers_empty_sources_revert_and_missing_files() {
        let mut d = doc(ArtifactType::Markdown, "content");
        d.reverted_from_version_id = Some("rv-1".into());
        let empty = format_attribution_markdown(&d, &[], "安全静态 HTML 副本");
        assert!(empty.contains("# 标题（v2）来源说明"));
        assert!(empty.contains("恢复来源版本 ID：`rv-1`"));
        assert!(empty.contains("此版本暂无已绑定的外部或附件来源。"));

        let mut src = source("A1");
        src.missing_attachment = true;
        src.published_at = None;
        src.safe_url = None;
        let out = format_attribution_markdown(&d, &[src], "PNG 图片");
        assert!(out.contains("**[A1]** 来源标题"));
        assert!(out.contains("依据：根据搜索摘要"));
        assert!(out.contains("发布：未知"));
        assert!(out.contains("位置：第 2 行"));
        assert!(out.contains("本地附件已删除或不可用"));
    }

    #[test]
    fn png_validation_rejects_all_invalid_shapes() {
        assert_eq!(validate_png_bytes(&[]).unwrap_err().message, "PNG payload cannot be empty");
        assert_eq!(
            validate_png_bytes(&vec![0u8; MAX_PNG_BYTES + 1])
                .unwrap_err()
                .message,
            "PNG payload exceeds 20 MiB limit"
        );
        assert_eq!(
            validate_png_bytes(b"short").unwrap_err().message,
            "invalid PNG header signature"
        );
        assert_eq!(
            validate_png_bytes(&minimal_png_with(1, 1, *b"IDAT", 13))
                .unwrap_err()
                .message,
            "invalid PNG IHDR chunk"
        );
        assert_eq!(
            validate_png_bytes(&minimal_png_with(1, 1, *b"IHDR", 12))
                .unwrap_err()
                .message,
            "invalid PNG IHDR chunk"
        );
        assert_eq!(
            validate_png_bytes(&minimal_png_with(0, 1, *b"IHDR", 13))
                .unwrap_err()
                .message,
            "PNG dimensions must be positive"
        );
        assert_eq!(
            validate_png_bytes(&minimal_png_with(1, 0, *b"IHDR", 13))
                .unwrap_err()
                .message,
            "PNG dimensions must be positive"
        );
        assert!(validate_png_bytes(&minimal_png_with(MAX_PNG_DIMENSION + 1, 1, *b"IHDR", 13))
            .unwrap_err()
            .message
            .contains("exceed maximum"));
        assert!(validate_png_bytes(&minimal_png_with(1, MAX_PNG_DIMENSION + 1, *b"IHDR", 13))
            .unwrap_err()
            .message
            .contains("exceed maximum"));
        let ok = validate_png_bytes(&minimal_png_with(2, 3, *b"IHDR", 13)).unwrap();
        assert_eq!((ok.width, ok.height), (2, 3));
    }

    #[test]
    fn pdf_validation_rejects_empty_oversized_bad_header_and_missing_eof() {
        assert_eq!(validate_pdf_bytes(&[]).unwrap_err().message, "PDF payload cannot be empty");
        assert_eq!(
            validate_pdf_bytes(&vec![b'A'; MAX_PDF_BYTES + 1])
                .unwrap_err()
                .message,
            "PDF payload exceeds 50 MiB limit"
        );
        assert_eq!(
            validate_pdf_bytes(b"not a pdf document").unwrap_err().message,
            "invalid PDF header signature"
        );
        assert_eq!(
            validate_pdf_bytes(b"%PDF-1.4\ntruncated").unwrap_err().message,
            "PDF payload is truncated (missing %%EOF)"
        );
        // EOF marker beyond the trailing 1024-byte window is not accepted.
        let mut far_eof = b"%PDF-1.4\n%%EOF\n\n".to_vec();
        far_eof.extend(std::iter::repeat_n(b'x', 1100));
        assert_eq!(
            validate_pdf_bytes(&far_eof).unwrap_err().message,
            "PDF payload is truncated (missing %%EOF)"
        );
        validate_pdf_bytes(b"%PDF-1.4\n%%EOF\n\n").unwrap();
    }
}
