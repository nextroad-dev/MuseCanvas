//! Artifact export module: raw 6-type export, safe static HTML/SVG copy sanitization,
//! PNG validation, source attribution sidecars, and atomic user-authorized file writing.

pub mod format;
pub mod path_guard;
pub mod pdf;
pub mod safe_static;
pub mod slides;

use crate::contract::{
    AppError, AppResult, ArtifactDocument, ArtifactExportMode, ArtifactExportPreview,
    ArtifactType, ExportRiskItem,
};
use format::{
    format_attribution_markdown, format_markdown_export, format_source_manifest_json,
    format_structured_json_export, raw_extension, validate_pdf_bytes, validate_png_bytes,
    SourceAttributionEntry,
};
use path_guard::{
    atomic_write_bytes, sanitize_file_stem, sidecar_path_for, validate_export_path,
};
use safe_static::{sanitize_html_copy, sanitize_svg_copy};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportMode {
    Raw,
    SafeStatic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRequest {
    pub target_path: String,
    pub mode: ExportMode,
    pub allow_overwrite: bool,
    pub include_sources_markdown: bool,
    pub include_sources_json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub written_path: String,
    pub sidecar_paths: Vec<String>,
    pub bytes_written: usize,
    pub sha256: String,
    pub mode_label: String,
    pub is_sanitized_copy: bool,
    pub warnings: Vec<String>,
    pub removed_tags: Vec<String>,
    pub removed_external_refs: usize,
    pub removed_handlers: usize,
}

/// Computes the suggested default file name for save dialogs (e.g., `六月经营概览-v1.json`).
pub fn suggested_file_name(doc: &ArtifactDocument, mode: ExportMode) -> String {
    let stem = sanitize_file_stem(&doc.title);
    let ext = raw_extension(doc.r#type, doc.language.as_deref());
    let suffix = match (mode, doc.r#type) {
        (ExportMode::SafeStatic, ArtifactType::Html | ArtifactType::Svg) => "-safe",
        _ => "",
    };
    format!("{stem}-v{}{suffix}.{ext}", doc.version_number)
}

/// Exports any of the 6 Artifact types (`raw` or `safeStatic` for HTML/SVG) atomically to a
/// user-authorized absolute path, optionally writing separate source attribution sidecars.
/// Validates main AND sidecar paths up front before committing any file so partial exports cannot occur.
pub fn export_artifact(
    doc: &ArtifactDocument,
    req: &ExportRequest,
    external_footnotes: Option<&str>,
    sources_manifest: Option<serde_json::Value>,
    sources: &[SourceAttributionEntry],
) -> AppResult<ExportOutcome> {
    export_artifact_with_override(doc, req, None, external_footnotes, sources_manifest, sources)
}

pub fn export_artifact_with_override(
    doc: &ArtifactDocument,
    req: &ExportRequest,
    markdown_body_override: Option<&str>,
    external_footnotes: Option<&str>,
    sources_manifest: Option<serde_json::Value>,
    sources: &[SourceAttributionEntry],
) -> AppResult<ExportOutcome> {
    let mut projected;
    let doc = if doc.r#type == ArtifactType::Composition {
        projected = doc.clone();
        projected.content = crate::artifact_spec::composer::visible(&doc.content)?;
        projected.sha256 = sha256_hex(projected.content.as_bytes());
        &projected
    } else { doc };
    let validated = validate_export_path(&req.target_path, req.allow_overwrite)?;
    let md_sidecar = if req.include_sources_markdown {
        Some(sidecar_path_for(&validated, ".sources.md", req.allow_overwrite)?)
    } else {
        None
    };
    let json_sidecar = if req.include_sources_json {
        Some(sidecar_path_for(&validated, ".sources.json", req.allow_overwrite)?)
    } else {
        None
    };
    let mut warnings = Vec::new();
    let mut removed_tags = Vec::new();
    let mut removed_external_refs = 0usize;
    let mut removed_handlers = 0usize;
    let mut is_sanitized_copy = false;

    let (payload, mode_label) = match (req.mode, doc.r#type) {
        (ExportMode::SafeStatic, ArtifactType::Html) => {
            let cleaned = sanitize_html_copy(&doc.content);
            removed_tags = cleaned.removed_tags;
            removed_external_refs = cleaned.removed_external_refs;
            removed_handlers = cleaned.removed_handlers;
            is_sanitized_copy = true;
            if !removed_tags.is_empty() || removed_external_refs > 0 || removed_handlers > 0 {
                warnings.push(format!(
                    "已安全净化：移除 {} 类标签、{} 处外部引用与 {} 个事件处理器。",
                    removed_tags.len(),
                    removed_external_refs,
                    removed_handlers
                ));
            }
            (cleaned.content, "安全静态 HTML 副本（已注入严格 CSP）".to_owned())
        }
        (ExportMode::SafeStatic, ArtifactType::Svg) => {
            let cleaned = sanitize_svg_copy(&doc.content);
            removed_tags = cleaned.removed_tags;
            removed_external_refs = cleaned.removed_external_refs;
            removed_handlers = cleaned.removed_handlers;
            is_sanitized_copy = true;
            if !removed_tags.is_empty() || removed_external_refs > 0 || removed_handlers > 0 {
                warnings.push(format!(
                    "已安全净化：移除 {} 类标签、{} 处外部引用与 {} 个事件处理器。",
                    removed_tags.len(),
                    removed_external_refs,
                    removed_handlers
                ));
            }
            (cleaned.content, "安全静态 SVG 副本".to_owned())
        }
        (ExportMode::SafeStatic, _) => {
            return Err(AppError::invalid(
                "安全静态副本导出仅适用于 HTML 和 SVG 作品",
            ));
        }
        (ExportMode::Raw, ArtifactType::Markdown) => (
            match markdown_body_override {
                Some(body) => body.to_owned(),
                None => format_markdown_export(doc, external_footnotes, sources),
            },
            "原始 Markdown（含离线来源脚注）".to_owned(),
        ),
        (ExportMode::Raw, ArtifactType::Code) => (doc.content.clone(), "原始代码文件".to_owned()),
        (ExportMode::Raw, ArtifactType::Html) => {
            warnings.push(
                "此为原始 HTML 文件，未经安全净化；打开前请确认内容可信，或改用“安全静态副本”导出。"
                    .to_owned(),
            );
            (doc.content.clone(), "原始 HTML（未经安全净化）".to_owned())
        }
        (ExportMode::Raw, ArtifactType::Svg) => {
            warnings.push(
                "此为原始 SVG 文件，未经安全净化；打开前请确认内容可信，或改用“安全静态副本”导出。"
                    .to_owned(),
            );
            (doc.content.clone(), "原始 SVG（未经安全净化）".to_owned())
        }
        (ExportMode::Raw, ArtifactType::Chart) => (
            format_structured_json_export(doc, sources_manifest.clone(), sources)?,
            "图表 JSON（含许可来源清单）".to_owned(),
        ),
        (ExportMode::Raw, ArtifactType::Composition) => (
            format_structured_json_export(doc, sources_manifest.clone(), sources)?,
            "组合页面 JSON（含许可来源清单）".to_owned(),
        ),
        (ExportMode::Raw, ArtifactType::Image) => (
            doc.content.clone(),
            "图片元数据 JSON".to_owned(),
        ),
        (ExportMode::Raw, ArtifactType::Sheet) => (
            doc.content.clone(),
            "表格数据导出".to_owned(),
        ),
        (ExportMode::Raw, ArtifactType::Slides) => (
            format_structured_json_export(doc, sources_manifest.clone(), sources)?,
            "演示文稿 JSON".to_owned(),
        ),
        (ExportMode::Raw, ArtifactType::WebApp) => {
            return Err(AppError::invalid("网页产物请使用可运行站点 ZIP 导出，清单 JSON 不是完整站点"));
        }
        (ExportMode::Raw, ArtifactType::Custom(_)) => (
            format_structured_json_export(doc, sources_manifest.clone(), sources)?,
            "自定义作品 JSON（含来源清单）".to_owned(),
        ),
    };

    // Prepare all sidecar contents before committing any file.
    let md_sidecar_bytes = md_sidecar
        .as_ref()
        .map(|_| format_attribution_markdown(doc, sources, &mode_label).into_bytes());
    let json_sidecar_bytes = match json_sidecar {
        Some(_) => Some(format_source_manifest_json(doc, sources_manifest, sources)?.into_bytes()),
        None => None,
    };

    let bytes = payload.as_bytes();
    let sha256 = sha256_hex(bytes);
    atomic_write_bytes(&validated, bytes, req.allow_overwrite)?;

    let mut sidecar_paths = Vec::new();
    if let (Some(sidecar), Some(data)) = (md_sidecar, md_sidecar_bytes) {
        atomic_write_bytes(&sidecar, &data, req.allow_overwrite)?;
        sidecar_paths.push(sidecar.target_path.to_string_lossy().into_owned());
    }
    if let (Some(sidecar), Some(data)) = (json_sidecar, json_sidecar_bytes) {
        atomic_write_bytes(&sidecar, &data, req.allow_overwrite)?;
        sidecar_paths.push(sidecar.target_path.to_string_lossy().into_owned());
    }

    Ok(ExportOutcome {
        written_path: validated.target_path.to_string_lossy().into_owned(),
        sidecar_paths,
        bytes_written: bytes.len(),
        sha256,
        mode_label,
        is_sanitized_copy,
        warnings,
        removed_tags,
        removed_external_refs,
        removed_handlers,
    })
}

/// Validates and atomically writes a client-rendered PNG export for standalone SVG/chart artifacts,
/// optionally accompanied by separate source attribution sidecar file(s).
/// Validates main AND sidecar paths up front before committing any file.
pub fn export_png(
    doc: &ArtifactDocument,
    target_path: &str,
    png_bytes: &[u8],
    allow_overwrite: bool,
    include_sources_markdown: bool,
    include_sources_json: bool,
    sources_manifest: Option<serde_json::Value>,
    sources: &[SourceAttributionEntry],
) -> AppResult<ExportOutcome> {
    if !matches!(
        doc.r#type,
        ArtifactType::Svg | ArtifactType::Chart | ArtifactType::Html | ArtifactType::Image
    ) {
        return Err(AppError::invalid("PNG 导出仅支持 SVG、图表或 HTML 作品"));
    }
    let png_info = validate_png_bytes(png_bytes)?;
    let validated = validate_export_path(target_path, allow_overwrite)?;
    let md_sidecar = if include_sources_markdown {
        Some(sidecar_path_for(&validated, ".sources.md", allow_overwrite)?)
    } else {
        None
    };
    let json_sidecar = if include_sources_json {
        Some(sidecar_path_for(&validated, ".sources.json", allow_overwrite)?)
    } else {
        None
    };

    let mode_label = format!("PNG 图片（{}×{}）", png_info.width, png_info.height);
    let md_sidecar_bytes = md_sidecar
        .as_ref()
        .map(|_| format_attribution_markdown(doc, sources, &mode_label).into_bytes());
    let json_sidecar_bytes = match json_sidecar {
        Some(_) => Some(format_source_manifest_json(doc, sources_manifest, sources)?.into_bytes()),
        None => None,
    };

    let sha256 = sha256_hex(png_bytes);
    atomic_write_bytes(&validated, png_bytes, allow_overwrite)?;

    let mut sidecar_paths = Vec::new();
    if let (Some(sidecar), Some(data)) = (md_sidecar, md_sidecar_bytes) {
        atomic_write_bytes(&sidecar, &data, allow_overwrite)?;
        sidecar_paths.push(sidecar.target_path.to_string_lossy().into_owned());
    }
    if let (Some(sidecar), Some(data)) = (json_sidecar, json_sidecar_bytes) {
        atomic_write_bytes(&sidecar, &data, allow_overwrite)?;
        sidecar_paths.push(sidecar.target_path.to_string_lossy().into_owned());
    }

    Ok(ExportOutcome {
        written_path: validated.target_path.to_string_lossy().into_owned(),
        sidecar_paths,
        bytes_written: png_bytes.len(),
        sha256,
        mode_label,
        is_sanitized_copy: true,
        warnings: Vec::new(),
        removed_tags: Vec::new(),
        removed_external_refs: 0,
        removed_handlers: 0,
    })
}

/// Validates target and optional sidecar paths up front before expensive offscreen rendering.
pub fn preflight_export_paths(
    target_path: &str,
    allow_overwrite: bool,
    include_sources_markdown: bool,
    include_sources_json: bool,
) -> AppResult<()> {
    let validated = validate_export_path(target_path, allow_overwrite)?;
    if include_sources_markdown {
        sidecar_path_for(&validated, ".sources.md", allow_overwrite)?;
    }
    if include_sources_json {
        sidecar_path_for(&validated, ".sources.json", allow_overwrite)?;
    }
    Ok(())
}

/// Validates and atomically writes a rendered PDF export for `composition` artifacts,
/// optionally accompanied by separate source attribution sidecar file(s).
pub fn export_pdf(
    doc: &ArtifactDocument,
    target_path: &str,
    pdf_bytes: &[u8],
    allow_overwrite: bool,
    include_sources_markdown: bool,
    include_sources_json: bool,
    sources_manifest: Option<serde_json::Value>,
    sources: &[SourceAttributionEntry],
) -> AppResult<ExportOutcome> {
    if !matches!(
        doc.r#type,
        ArtifactType::Composition | ArtifactType::Slides | ArtifactType::Html | ArtifactType::Markdown
    ) {
        return Err(AppError::invalid("PDF 导出仅支持组合页面、演示文稿、HTML 或 Markdown 作品"));
    }
    validate_pdf_bytes(pdf_bytes)?;
    let validated = validate_export_path(target_path, allow_overwrite)?;
    let md_sidecar = if include_sources_markdown {
        Some(sidecar_path_for(&validated, ".sources.md", allow_overwrite)?)
    } else {
        None
    };
    let json_sidecar = if include_sources_json {
        Some(sidecar_path_for(&validated, ".sources.json", allow_overwrite)?)
    } else {
        None
    };

    let mode_label = "PDF 文档".to_owned();
    let md_sidecar_bytes = md_sidecar
        .as_ref()
        .map(|_| format_attribution_markdown(doc, sources, &mode_label).into_bytes());
    let json_sidecar_bytes = match json_sidecar {
        Some(_) => Some(format_source_manifest_json(doc, sources_manifest, sources)?.into_bytes()),
        None => None,
    };

    let sha256 = sha256_hex(pdf_bytes);
    atomic_write_bytes(&validated, pdf_bytes, allow_overwrite)?;

    let mut sidecar_paths = Vec::new();
    if let (Some(sidecar), Some(data)) = (md_sidecar, md_sidecar_bytes) {
        atomic_write_bytes(&sidecar, &data, allow_overwrite)?;
        sidecar_paths.push(sidecar.target_path.to_string_lossy().into_owned());
    }
    if let (Some(sidecar), Some(data)) = (json_sidecar, json_sidecar_bytes) {
        atomic_write_bytes(&sidecar, &data, allow_overwrite)?;
        sidecar_paths.push(sidecar.target_path.to_string_lossy().into_owned());
    }

    Ok(ExportOutcome {
        written_path: validated.target_path.to_string_lossy().into_owned(),
        sidecar_paths,
        bytes_written: pdf_bytes.len(),
        sha256,
        mode_label,
        is_sanitized_copy: true,
        warnings: Vec::new(),
        removed_tags: Vec::new(),
        removed_external_refs: 0,
        removed_handlers: 0,
    })
}

/// Builds a real export preflight preview: inspects pagination breaks, inline scripts/handlers,
/// missing local image references, and external URLs, and returns a version-bound digest.
pub fn inspect_export_preview(
    doc: &ArtifactDocument,
    mode: ArtifactExportMode,
    page_breaks: &[u32],
    known_local_paths: &[String],
) -> ArtifactExportPreview {
    inspect_export_preview_with_print_payload(doc, mode, page_breaks, known_local_paths, None)
}

/// Variant of [`inspect_export_preview`] that also binds the exact PDF print HTML payload
/// (`print_payload`) into the digest, so a different/tampered `pdfHtml` cannot pass validation
/// against a preview issued for other content.
pub fn inspect_export_preview_with_print_payload(
    doc: &ArtifactDocument,
    mode: ArtifactExportMode,
    page_breaks: &[u32],
    known_local_paths: &[String],
    print_payload: Option<&str>,
) -> ArtifactExportPreview {
    let mut manifest: Vec<ExportRiskItem> = Vec::new();
    let mut missing_images: Vec<String> = Vec::new();
    let mut external_links: Vec<String> = Vec::new();
    let mut has_inline_scripts = false;

    let lower = doc.content.to_ascii_lowercase();
    if lower.contains("<script") || lower.contains("onload=") || lower.contains("onclick=") || lower.contains("onerror=") {
        has_inline_scripts = true;
        manifest.push(ExportRiskItem {
            kind: "inlineScript".into(),
            detail: "文档包含内联脚本或事件处理器，安全静态/离线导出将自动移除".into(),
            severity: "warning".into(),
        });
    }

    // Extract src="..." / href="..." references for external link & missing local image detection.
    let known_set: std::collections::HashSet<&str> =
        known_local_paths.iter().map(String::as_str).collect();
    for attr in ["src=", "href="] {
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find(attr) {
            let start = cursor + rel + attr.len();
            let rest = &doc.content[start..];
            let trimmed = rest.trim_start();
            let quote = trimmed.as_bytes().first().copied();
            let value = if matches!(quote, Some(b'"') | Some(b'\'')) {
                let q = quote.unwrap() as char;
                trimmed[1..].split(q).next().unwrap_or("").trim()
            } else {
                trimmed.split_whitespace().next().unwrap_or("").trim()
            };
            if value.starts_with("http://") || value.starts_with("https://") || value.starts_with("//") {
                if !external_links.iter().any(|x| x == value) {
                    external_links.push(value.to_owned());
                    manifest.push(ExportRiskItem {
                        kind: "externalLink".into(),
                        detail: format!("外链资源：{value}"),
                        severity: "warning".into(),
                    });
                }
            } else if attr == "src="
                && !value.is_empty()
                && !value.starts_with("data:")
                && !value.starts_with("blob:")
                && !value.starts_with('#')
                && !known_set.contains(value)
            {
                if !missing_images.iter().any(|x| x == value) {
                    missing_images.push(value.to_owned());
                    manifest.push(ExportRiskItem {
                        kind: "missingImage".into(),
                        detail: format!("本地引用缺失：{value}"),
                        severity: "error".into(),
                    });
                }
            }
            cursor = start + 1;
            if cursor >= lower.len() {
                break;
            }
        }
    }

    let mut sorted_breaks: Vec<u32> = page_breaks.iter().copied().filter(|&b| b > 0).collect();
    sorted_breaks.sort_unstable();
    sorted_breaks.dedup();
    let page_count = if doc.r#type == ArtifactType::Slides && sorted_breaks.is_empty() {
        serde_json::from_str::<serde_json::Value>(&doc.content)
            .ok()
            .and_then(|v| {
                v.get("pages")
                    .and_then(|p| p.as_array())
                    .or_else(|| v.get("slides").and_then(|s| s.as_array()))
                    .map(|arr| arr.len().max(1) as u32)
            })
            .unwrap_or(1)
    } else {
        let embedded_breaks = lower.matches("page-break-after:always").count()
            .max(lower.matches("break-after:page").count()) as u32;
        (sorted_breaks.len() as u32)
            .max(embedded_breaks)
            .saturating_add(1)
    };

    let mut sorted_known: Vec<String> = known_local_paths.iter().cloned().collect();
    sorted_known.sort();
    sorted_known.dedup();
    let print_payload_hash = if mode == ArtifactExportMode::Pdf {
        print_payload
            .filter(|html| !html.trim().is_empty())
            .map(|html| sha256_hex(html.as_bytes()))
            .unwrap_or_else(|| "missing-print-payload".to_owned())
    } else {
        "n/a".to_owned()
    };
    let digest_input = format!(
        "{}|{}|{:?}|{:?}|{:?}|pdfHtml:{}",
        doc.version_id, doc.sha256, mode, sorted_breaks, sorted_known, print_payload_hash
    );
    let digest = sha256_hex(digest_input.as_bytes());

    ArtifactExportPreview {
        artifact_id: doc.id.clone(),
        version_id: doc.version_id.clone(),
        mode,
        page_breaks: sorted_breaks,
        page_count,
        manifest,
        digest,
        has_inline_scripts,
        missing_images,
        external_links,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::path_guard::{atomic_write_bytes_with_hook, validate_export_path};
    use std::fs;
    use std::path::PathBuf;

    fn tmp_dir(label: &str) -> PathBuf {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-export-{label}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn sample_doc(artifact_type: ArtifactType, title: &str, content: &str, language: Option<&str>) -> ArtifactDocument {
        ArtifactDocument {
            id: uuid::Uuid::now_v7().to_string(),
            conversation_id: uuid::Uuid::now_v7().to_string(),
            r#type: artifact_type,
            title: title.to_owned(),
            version_id: uuid::Uuid::now_v7().to_string(),
            version_number: 1,
            parent_version_id: None,
            source: "agent".to_owned(),
            message_id: None,
            language: language.map(str::to_owned),
            content: content.to_owned(),
            sha256: sha256_hex(content.as_bytes()),
            change_summary: Some("创建样本".to_owned()),
            reverted_from_version_id: None,
            created_at: 1_766_000_000_000,
        }
    }

    #[test]
    fn artifact_v2_export_omits_tray_and_internal_ids(){
        let doc=sample_doc(ArtifactType::Composition,"Title",include_str!("../../../tests/composer.json"),None);
        let out=format_structured_json_export(&doc,None,&[]).unwrap();
        assert!(!out.contains("PRIVATE_TRAY"));
        assert!(!out.contains("conversationId"));
        assert!(out.contains("Title"));
    }

    fn sample_sources() -> Vec<SourceAttributionEntry> {
        vec![
            SourceAttributionEntry {
                local_label: "A1".to_owned(),
                source_id: "src-manual-1".to_owned(),
                title: "行业季度公开报告".to_owned(),
                domain: Some("example.org".to_owned()),
                safe_url: Some("https://example.org/q4-report".to_owned()),
                published_at: Some("2026-10-01".to_owned()),
                retrieved_at: 1_766_000_000_000,
                provider_name: Some("Exa · 默认".to_owned()),
                snippet_basis: "根据搜索摘要".to_owned(),
                locator_summary: None,
                missing_attachment: false,
            },
            SourceAttributionEntry {
                local_label: "F1".to_owned(),
                source_id: "src-file-1".to_owned(),
                title: "季度营收.csv".to_owned(),
                domain: None,
                safe_url: None,
                published_at: None,
                retrieved_at: 1_766_000_000_000,
                provider_name: None,
                snippet_basis: "表格行摘录".to_owned(),
                locator_summary: Some("第 2–4 行".to_owned()),
                missing_attachment: false,
            },
        ]
    }

    /// Minimal valid uncompressed PNG encoder for pure-Rust offline test fixtures (no external crate).
    fn encode_minimal_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            !crc
        }
        fn adler32(data: &[u8]) -> u32 {
            let (mut a, mut b) = (1u32, 0u32);
            for &byte in data {
                a = (a + u32::from(byte)) % 65_521;
                b = (b + a) % 65_521;
            }
            (b << 16) | a
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }

        let mut raw = Vec::with_capacity(((width * 4 + 1) * height) as usize);
        for _ in 0..height {
            raw.push(0); // filter type 0
            for _ in 0..width {
                raw.extend_from_slice(&rgba);
            }
        }
        let mut zlib = vec![0x78, 0x01]; // zlib header
        let mut pos = 0usize;
        while pos < raw.len() {
            let remaining = raw.len() - pos;
            let block_len = remaining.min(65_535);
            let is_final = if pos + block_len >= raw.len() { 1u8 } else { 0u8 };
            zlib.push(is_final);
            let len_u16 = block_len as u16;
            zlib.extend_from_slice(&len_u16.to_le_bytes());
            zlib.extend_from_slice(&(!len_u16).to_le_bytes());
            zlib.extend_from_slice(&raw[pos..pos + block_len]);
            pos += block_len;
        }
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
        chunk(&mut png, b"IHDR", &ihdr);
        chunk(&mut png, b"IDAT", &zlib);
        chunk(&mut png, b"IEND", &[]);
        png
    }

    #[test]
    fn safe_static_html_strips_scripts_handlers_and_external_refs_and_injects_csp() {
        let dirty = r##"<!doctype html>
<html>
<head>
  <link rel="stylesheet" href="https://evil.example/a.css">
  <style>
    @import url('https://evil.example/font.css');
    .ok { background: url(#grad1); color: #111; }
    .bad { background: url(https://tracker.example/p.png); width: expression(alert(1)); }
  </style>
  <script>window.evil = 1; fetch("https://evil.example")</script>
</head>
<body onload="alert(1)">
  <h1 onclick="steal()">季度报告</h1>
  <iframe src="https://evil.example/frame"></iframe>
  <a href="javascript:alert(2)">bad link</a>
  <a href="https://evil.example/out">ext link</a>
  <img src="https://tracker.example/pixel.gif" onerror="alert(3)">
  <button onclick="doIt()">查看</button>
  <svg viewBox="0 0 100 50">
    <defs><linearGradient id="grad1"><stop offset="0%" stop-color="#168a49"/></linearGradient></defs>
    <foreignObject><div xmlns="http://www.w3.org/1999/xhtml"><script>alert(4)</script></div></foreignObject>
    <rect width="100" height="50" fill="url(#grad1)"/>
  </svg>
</body>
</html>"##;
        let result = sanitize_html_copy(dirty);
        assert!(result.content.contains("Content-Security-Policy"));
        assert!(result.content.contains("script-src 'none'"));
        assert!(!result.content.to_ascii_lowercase().contains("<script"));
        assert!(!result.content.to_ascii_lowercase().contains("<iframe"));
        assert!(!result.content.to_ascii_lowercase().contains("<link"));
        assert!(!result.content.to_ascii_lowercase().contains("<foreignobject"));
        assert!(!result.content.to_ascii_lowercase().contains("onload="));
        assert!(!result.content.to_ascii_lowercase().contains("onclick="));
        assert!(!result.content.to_ascii_lowercase().contains("onerror="));
        assert!(!result.content.to_ascii_lowercase().contains("javascript:"));
        assert!(!result.content.to_ascii_lowercase().contains("@import"));
        assert!(!result.content.contains("https://evil.example"));
        assert!(!result.content.contains("https://tracker.example"));
        assert!(result.content.contains("url(#grad1)"));
        assert!(result.content.contains("mc-static-btn"));
        assert!(result.removed_tags.contains(&"script".to_owned()));
        assert!(result.removed_tags.contains(&"iframe".to_owned()));
        assert!(result.removed_tags.contains(&"foreignobject".to_owned()));
        assert!(result.removed_external_refs >= 4);
        assert!(result.removed_handlers >= 3);
    }

    #[test]
    fn safe_static_svg_preserves_internal_gradients_and_strips_active_content() {
        let dirty_svg = r##"<svg viewBox="0 0 200 100" onload="alert(1)">
  <defs><linearGradient id="g1"><stop offset="0%" stop-color="#168a49"/></linearGradient></defs>
  <script>alert(1)</script>
  <foreignObject width="50" height="50"><div>x</div></foreignObject>
  <rect width="200" height="100" fill="url(#g1)" />
  <image href="https://evil.example/a.png" />
  <use xlink:href="#g1" />
</svg>"##;
        let res = sanitize_svg_copy(dirty_svg);
        assert!(res.content.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(res.content.contains("fill=\"url(#g1)\""));
        assert!(res.content.contains("xlink:href=\"#g1\""));
        assert!(!res.content.to_ascii_lowercase().contains("<script"));
        assert!(!res.content.to_ascii_lowercase().contains("<foreignobject"));
        assert!(!res.content.to_ascii_lowercase().contains("onload"));
        assert!(!res.content.contains("https://evil.example"));
    }

    #[test]
    fn safe_static_blocks_smil_entity_obfuscation_css_escapes_and_preserves_doctype_line1() {
        let smil_svg = r#"<svg viewBox="0 0 100 100">
  <set attributeName="href" to="&#x6a;avascript:alert(1)"/>
  <animate attributeName="xlink:href" from="java&#x73;cript:alert(2)" to="x"/>
  <a href="java&#x09;script&colon;alert(3)"><rect width="10" height="10"/></a>
  <rect width="10" height="10" fill="green"/>
</svg>"#;
        let svg_res = sanitize_svg_copy(smil_svg);
        let lower_svg = svg_res.content.to_ascii_lowercase();
        assert!(!lower_svg.contains("<set"));
        assert!(!lower_svg.contains("<animate"));
        assert!(!lower_svg.contains("javascript"));
        assert!(!lower_svg.contains("&#x6a;"));
        assert!(!lower_svg.contains("href="));

        let tricky_html = r#"<!doctype html>
<!-- hidden <script>alert(0)</script> -->
<html>
<head>
  <style>
    @im/**/port url('https://evil.example/1.css');
    @\69mport url('https://evil.example/2.css');
    .a { background: u\72l(https://evil.example/3.png); }
    .b { width: expre/**/ssion(alert(4)); }
  </style>
  <script>const s = "<script>nested literal"; alert(5);</script>
</head>
<body><p>安全正文</p></body>
</html>"#;
        let html_res = sanitize_html_copy(tricky_html);
        assert!(html_res.content.starts_with("<!doctype html>\n"), "doctype must be on line 1");
        let lower_html = html_res.content.to_ascii_lowercase();
        assert!(!lower_html.contains("<script"));
        assert!(!lower_html.contains("alert(5)"));
        assert!(!lower_html.contains("@import"));
        assert!(!lower_html.contains("evil.example"));
        assert!(!lower_html.contains("expression("));
        assert!(html_res.content.contains("安全正文"));
    }

    #[test]
    fn sidecar_conflict_aborts_before_writing_main_file() {
        let dir = tmp_dir("sidecar-preflight");
        let doc = sample_doc(ArtifactType::Markdown, "预检", "# 预检\n\n正文", None);
        let main_path = dir.join("report.md");
        let sidecar_path = dir.join("report.sources.md");
        fs::write(&sidecar_path, "existing sidecar").unwrap();

        assert!(export_artifact(
            &doc,
            &ExportRequest {
                target_path: main_path.to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: true,
                include_sources_json: false,
            },
            None,
            None,
            &sample_sources(),
        )
        .is_err());
        assert!(!main_path.exists(), "main file must NOT be written if sidecar preflight fails");
        assert_eq!(fs::read_to_string(&sidecar_path).unwrap(), "existing sidecar");

        // Same check for PNG export
        let chart_doc = sample_doc(
            ArtifactType::Chart,
            "图",
            r#"{"schemaVersion":1,"kind":"bar","categories":["Q1"],"series":[{"name":"S","values":[1]}]}"#,
            None,
        );
        let png_path = dir.join("report.png");
        let png_bytes = encode_minimal_png(2, 2, [22, 138, 73, 255]);
        assert!(export_png(
            &chart_doc,
            png_path.to_str().unwrap(),
            &png_bytes,
            false,
            true,
            false,
            None,
            &sample_sources(),
        )
        .is_err());
        assert!(!png_path.exists(), "PNG file must NOT be written if sidecar preflight fails");

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn path_guard_rejects_traversal_reserved_names_relative_and_overwrite() {
        let dir = tmp_dir("guard");
        assert!(validate_export_path("relative/out.md", false).is_err());
        assert!(validate_export_path(&format!("{}/../escape.md", dir.display()), false).is_err());
        assert!(validate_export_path(&format!("{}/CON.txt", dir.display()), false).is_err());
        assert!(validate_export_path(&format!("{}/nul", dir.display()), false).is_err());
        assert!(validate_export_path(&format!("{}/bad\0.md", dir.display()), false).is_err());
        assert!(validate_export_path(&format!("{}/trailing.", dir.display()), false).is_err());
        assert!(validate_export_path(&format!("{}/missing-dir/file.md", dir.display()), false).is_err());

        let existing = dir.join("exists.md");
        fs::write(&existing, "old").unwrap();
        assert!(validate_export_path(existing.to_str().unwrap(), false).is_err());
        assert!(validate_export_path(existing.to_str().unwrap(), true).is_ok());

        // Simulated write failure leaves existing file untouched and cleans temp file.
        let validated = validate_export_path(existing.to_str().unwrap(), true).unwrap();
        let err = atomic_write_bytes_with_hook(&validated, b"partial-new", true, |_, _| {
            Err(AppError::internal("simulated disk full"))
        })
        .unwrap_err();
        assert!(err.message.contains("disk full"));
        assert_eq!(fs::read_to_string(&existing).unwrap(), "old");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exports_all_six_types_png_and_source_sidecars() {
        let dir = tmp_dir("all-six");
        let sources = sample_sources();
        let report_v1 = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let svg_sample = include_str!("../../tests/fixtures/artifact/architecture_infographic.svg");

        // 1. Markdown with offline footnotes
        let md_doc = sample_doc(ArtifactType::Markdown, "季度总结", "# 季度总结\n\n收入稳步增长 [^A1]。", None);
        let md_out = export_artifact(
            &md_doc,
            &ExportRequest {
                target_path: dir.join("report.md").to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: true,
            },
            None,
            None,
            &sources,
        )
        .unwrap();
        let md_text = fs::read_to_string(&md_out.written_path).unwrap();
        assert!(md_text.contains("[^A1] 行业季度公开报告"));
        assert!(md_text.contains("[^F1] 季度营收.csv"));
        assert_eq!(md_out.sidecar_paths.len(), 1);

        // 2. Code
        let code_doc = sample_doc(ArtifactType::Code, "计算器", "pub fn sum(a: i32, b: i32) -> i32 { a + b }", Some("rust"));
        assert_eq!(suggested_file_name(&code_doc, ExportMode::Raw), "计算器-v1.rs");
        let code_out = export_artifact(
            &code_doc,
            &ExportRequest {
                target_path: dir.join("calc.rs").to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(fs::read_to_string(&code_out.written_path).unwrap().contains("pub fn sum"));

        // 3. HTML raw warning vs safe static copy
        let html_doc = sample_doc(ArtifactType::Html, "演示页", r#"<!doctype html><html><body>
            <h1>Hi</h1>
            <script>window.__unsafeExportRan = true; fetch('http://127.0.0.1:1425/blocked/script')</script>
            <img src="http://127.0.0.1:1425/blocked/image" onerror="window.__unsafeExportRan = true">
            <iframe src="http://127.0.0.1:1425/blocked/frame"></iframe>
            <style>@import 'http://127.0.0.1:1425/blocked/style'; body { background: url('http://127.0.0.1:1425/blocked/css') }</style>
            <a href="javascript:window.__unsafeExportRan=true">Static link</a>
            </body></html>"#, Some("html"));
        let html_raw = export_artifact(
            &html_doc,
            &ExportRequest {
                target_path: dir.join("raw.html").to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(!html_raw.is_sanitized_copy);
        assert!(html_raw.warnings.iter().any(|w| w.contains("未经安全净化")));

        let html_safe = export_artifact(
            &html_doc,
            &ExportRequest {
                target_path: dir.join("safe.html").to_string_lossy().into_owned(),
                mode: ExportMode::SafeStatic,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(html_safe.is_sanitized_copy);
        let safe_text = fs::read_to_string(&html_safe.written_path).unwrap();
        assert!(!safe_text.to_ascii_lowercase().contains("<script"));
        assert!(safe_text.contains("Content-Security-Policy"));
        assert!(!safe_text.contains("127.0.0.1:1425"));
        assert!(!safe_text.contains("__unsafeExportRan"));
        assert!(!safe_text.contains("<iframe"));

        // 4. SVG raw vs safe static
        let svg_doc = sample_doc(ArtifactType::Svg, "架构图", svg_sample, Some("svg"));
        let svg_safe = export_artifact(
            &svg_doc,
            &ExportRequest {
                target_path: dir.join("arch-safe.svg").to_string_lossy().into_owned(),
                mode: ExportMode::SafeStatic,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(fs::read_to_string(&svg_safe.written_path).unwrap().contains("url(#mcGrad)"));

        // 5. Chart JSON + PNG sidecar
        let chart_json = r#"{"schemaVersion":1,"kind":"bar","title":"收入趋势","categories":["Q1","Q2"],"series":[{"name":"收入","values":[100,150]}]}"#;
        let chart_doc = sample_doc(ArtifactType::Chart, "收入趋势图", chart_json, None);
        let chart_out = export_artifact(
            &chart_doc,
            &ExportRequest {
                target_path: dir.join("chart.json").to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &sources,
        )
        .unwrap();
        let chart_val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&chart_out.written_path).unwrap()).unwrap();
        assert_eq!(chart_val["exportFormat"], "musecanvas.artifact.v1");
        assert_eq!(chart_val["sources"].as_array().unwrap().len(), 2);

        let png_bytes = encode_minimal_png(4, 4, [22, 138, 73, 255]);
        let png_out = export_png(
            &chart_doc,
            &dir.join("chart.png").to_string_lossy(),
            &png_bytes,
            false,
            true,
            true,
            None,
            &sources,
        )
        .unwrap();
        assert_eq!(png_out.sidecar_paths.len(), 2);
        assert!(fs::read_to_string(&png_out.sidecar_paths[0]).unwrap().contains("行业季度公开报告"));
        // Reject fake PNG bytes
        assert!(export_png(&chart_doc, &dir.join("bad.png").to_string_lossy(), b"not a png", false, false, false, None, &[]).is_err());

        // 6. Composition JSON
        let comp_doc = sample_doc(ArtifactType::Composition, "月报", report_v1, None);
        let comp_out = export_artifact(
            &comp_doc,
            &ExportRequest {
                target_path: dir.join("comp.json").to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &sources,
        )
        .unwrap();
        let comp_val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&comp_out.written_path).unwrap()).unwrap();
        assert_eq!(comp_val["spec"]["schemaVersion"], 1);
        assert_eq!(comp_val["sources"].as_array().unwrap().len(), 2);

        // Save synthetic verification samples (chart PNG + sidecar + safe static HTML) for verifier inspection.
        let sample_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join("sample-exports");
        fs::create_dir_all(&sample_dir).unwrap();
        let _ = export_png(
            &chart_doc,
            &sample_dir.join("chart-sample.png").to_string_lossy(),
            &png_bytes,
            true,
            true,
            false,
            None,
            &sources,
        )
        .unwrap();
        let _ = export_artifact(
            &html_doc,
            &ExportRequest {
                target_path: sample_dir.join("safe-static-sample.html").to_string_lossy().into_owned(),
                mode: ExportMode::SafeStatic,
                allow_overwrite: true,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_pdf_validates_type_signature_sidecars_and_writes_atomically() {
        let dir = tmp_dir("pdf");
        let sources = sample_sources();
        let report_v1 = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let comp_doc = sample_doc(ArtifactType::Composition, "月报", report_v1, None);
        let md_doc = sample_doc(ArtifactType::Markdown, "文档", "# hi", None);
        let valid_pdf = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";

        // Markdown/HTML/Slides/Composition are supported PDF targets; unsupported types are rejected.
        let md_pdf = export_pdf(
            &md_doc,
            &dir.join("md.pdf").to_string_lossy(),
            valid_pdf,
            false,
            false,
            false,
            None,
            &[],
        )
        .unwrap();
        assert!(std::path::Path::new(&md_pdf.written_path).is_file());
        let html_doc = sample_doc(ArtifactType::Html, "网页", "<html><body>hi</body></html>", None);
        let html_pdf = export_pdf(
            &html_doc,
            &dir.join("html.pdf").to_string_lossy(),
            valid_pdf,
            false,
            false,
            false,
            None,
            &[],
        )
        .unwrap();
        assert!(std::path::Path::new(&html_pdf.written_path).is_file());
        let chart_doc = sample_doc(ArtifactType::Chart, "图表", "{}", None);
        assert!(export_pdf(
            &chart_doc,
            &dir.join("chart.pdf").to_string_lossy(),
            valid_pdf,
            false,
            false,
            false,
            None,
            &[],
        )
        .is_err());
        assert!(export_pdf(
            &comp_doc,
            &dir.join("bad.pdf").to_string_lossy(),
            b"not a pdf",
            false,
            false,
            false,
            None,
            &[],
        )
        .is_err());
        assert!(export_pdf(
            &comp_doc,
            &dir.join("trunc.pdf").to_string_lossy(),
            b"%PDF-1.4\n1 0 obj<<>>endobj\n",
            false,
            false,
            false,
            None,
            &[],
        )
        .is_err());

        // Sidecar conflict aborts before writing main PDF.
        let conflict_pdf = dir.join("conflict.pdf");
        let conflict_sidecar = dir.join("conflict.sources.md");
        fs::write(&conflict_sidecar, "existing").unwrap();
        assert!(export_pdf(
            &comp_doc,
            &conflict_pdf.to_string_lossy(),
            valid_pdf,
            false,
            true,
            false,
            None,
            &sources,
        )
        .is_err());
        assert!(!conflict_pdf.exists());

        // Valid write with JSON sidecar succeeds and preserves bytes + SHA-256.
        let target = dir.join("report.pdf");
        let out = export_pdf(
            &comp_doc,
            &target.to_string_lossy(),
            valid_pdf,
            false,
            false,
            true,
            None,
            &sources,
        )
        .unwrap();
        assert_eq!(out.bytes_written, valid_pdf.len());
        assert_eq!(fs::read(&target).unwrap(), valid_pdf);
        assert_eq!(out.sidecar_paths.len(), 1);
        assert!(fs::read_to_string(&out.sidecar_paths[0])
            .unwrap()
            .contains("行业季度公开报告"));

        // Sanitize print HTML preserves large PNG data URLs while stripping scripts and external links.
        let large_png_data_url = format!("data:image/png;base64,{}", "A".repeat(150_000));
        let dirty_print = format!(
            r#"<!doctype html><html><head><script>alert(1)</script></head><body onload="x()"><img src="{large_png_data_url}"><img src="https://evil.example/a.png"></body></html>"#
        );
        let cleaned = safe_static::sanitize_print_html(&dirty_print);
        assert!(!cleaned.content.to_ascii_lowercase().contains("<script"));
        assert!(!cleaned.content.to_ascii_lowercase().contains("onload="));
        assert!(!cleaned.content.contains("https://evil.example"));
        assert!(cleaned.content.contains(&large_png_data_url));

        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn suggested_file_name_marks_safe_static_html_and_svg_suffixes() {
        let html = sample_doc(ArtifactType::Html, "演示页", "<p>x</p>", Some("html"));
        let svg = sample_doc(ArtifactType::Svg, "图", "<svg></svg>", Some("svg"));
        let md = sample_doc(ArtifactType::Markdown, "说明", "# x", None);
        assert_eq!(suggested_file_name(&html, ExportMode::SafeStatic), "演示页-v1-safe.html");
        assert_eq!(suggested_file_name(&html, ExportMode::Raw), "演示页-v1.html");
        assert_eq!(suggested_file_name(&svg, ExportMode::SafeStatic), "图-v1-safe.svg");
        assert_eq!(suggested_file_name(&md, ExportMode::SafeStatic), "说明-v1.md");
    }

    #[test]
    fn export_validates_safe_static_modes_and_reports_sanitization_warnings() {
        let dir = tmp_dir("safe-static-warnings");
        let dirty_html = sample_doc(
            ArtifactType::Html,
            "脏页面",
            "<!doctype html><html><body onload=\"x()\"><script>alert(1)</script><a href=\"https://evil.example\">x</a></body></html>",
            Some("html"),
        );
        let html_out = export_artifact(
            &dirty_html,
            &ExportRequest {
                target_path: dir.join("dirty-safe.html").to_string_lossy().into_owned(),
                mode: ExportMode::SafeStatic,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(html_out.is_sanitized_copy);
        assert!(html_out.warnings.iter().any(|w| w.contains("已安全净化")));
        assert_eq!(html_out.removed_handlers, 1);

        let dirty_svg = sample_doc(
            ArtifactType::Svg,
            "脏图",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"x()\"><script>alert(1)</script><image href=\"https://evil.example/a.png\"/></svg>",
            Some("svg"),
        );
        let svg_out = export_artifact(
            &dirty_svg,
            &ExportRequest {
                target_path: dir.join("dirty-safe.svg").to_string_lossy().into_owned(),
                mode: ExportMode::SafeStatic,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(svg_out.warnings.iter().any(|w| w.contains("已安全净化")));
        assert!(svg_out.mode_label.contains("安全静态 SVG"));

        let raw_svg = export_artifact(
            &dirty_svg,
            &ExportRequest {
                target_path: dir.join("raw.svg").to_string_lossy().into_owned(),
                mode: ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(!raw_svg.is_sanitized_copy);
        assert!(raw_svg.warnings.iter().any(|w| w.contains("未经安全净化")));

        let md = sample_doc(ArtifactType::Markdown, "md", "# x", None);
        assert_eq!(
            export_artifact(
                &md,
                &ExportRequest {
                    target_path: dir.join("bad-safe.md").to_string_lossy().into_owned(),
                    mode: ExportMode::SafeStatic,
                    allow_overwrite: false,
                    include_sources_markdown: false,
                    include_sources_json: false,
                },
                None,
                None,
                &[],
            )
            .unwrap_err()
            .message,
            "安全静态副本导出仅适用于 HTML 和 SVG 作品"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_png_rejects_wrong_type_and_covers_sidecar_combinations() {
        let dir = tmp_dir("png-combos");
        let png_bytes = encode_minimal_png(1, 1, [1, 2, 3, 255]);
        let md = sample_doc(ArtifactType::Markdown, "md", "# x", None);
        assert!(export_png(
            &md,
            &dir.join("bad.png").to_string_lossy(),
            &png_bytes,
            false,
            false,
            false,
            None,
            &[],
        )
        .is_err());

        let chart = sample_doc(
            ArtifactType::Chart,
            "图",
            r#"{"schemaVersion":1,"kind":"bar","categories":["Q1"],"series":[{"name":"S","values":[1]}]}"#,
            None,
        );
        let md_only = export_png(
            &chart,
            &dir.join("md-only.png").to_string_lossy(),
            &png_bytes,
            false,
            true,
            false,
            None,
            &sample_sources(),
        )
        .unwrap();
        assert_eq!(md_only.sidecar_paths.len(), 1);
        assert!(md_only.sidecar_paths[0].ends_with(".sources.md"));

        let json_only = export_png(
            &chart,
            &dir.join("json-only.png").to_string_lossy(),
            &png_bytes,
            false,
            false,
            true,
            None,
            &sample_sources(),
        )
        .unwrap();
        assert_eq!(json_only.sidecar_paths.len(), 1);
        assert!(json_only.sidecar_paths[0].ends_with(".sources.json"));

        let none = export_png(
            &chart,
            &dir.join("none.png").to_string_lossy(),
            &png_bytes,
            false,
            false,
            false,
            None,
            &[],
        )
        .unwrap();
        assert!(none.sidecar_paths.is_empty());
        assert!(none.mode_label.contains("1×1"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preflight_export_paths_checks_target_and_sidecars() {
        let dir = tmp_dir("preflight");
        let target = dir.join("out.md").to_string_lossy().into_owned();
        preflight_export_paths(&target, false, true, true).unwrap();

        fs::write(dir.join("out.md"), "exists").unwrap();
        assert!(preflight_export_paths(&target, false, false, false).is_err());
        preflight_export_paths(&target, true, false, false).unwrap();

        let target2 = dir.join("fresh.md").to_string_lossy().into_owned();
        fs::write(dir.join("fresh.sources.md"), "exists").unwrap();
        assert!(preflight_export_paths(&target2, false, true, false).is_err());
        assert!(!dir.join("fresh.md").exists());

        let target3 = dir.join("fresh2.md").to_string_lossy().into_owned();
        fs::write(dir.join("fresh2.sources.json"), "exists").unwrap();
        assert!(preflight_export_paths(&target3, false, false, true).is_err());

        assert!(preflight_export_paths(
            &dir.join("missing-dir/file.md").to_string_lossy(),
            false,
            false,
            false,
        )
        .is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_pdf_covers_sidecar_combinations_and_manifest_override() {
        let dir = tmp_dir("pdf-sidecars");
        let report = include_str!("../../tests/fixtures/artifact/monthly_report.json");
        let comp = sample_doc(ArtifactType::Composition, "月报", report, None);
        let valid_pdf = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";
        let manifest = Some(serde_json::json!({"sources": [{"localLabel": "M1"}]}));

        let both = export_pdf(
            &comp,
            &dir.join("both.pdf").to_string_lossy(),
            valid_pdf,
            false,
            true,
            true,
            manifest.clone(),
            &sample_sources(),
        )
        .unwrap();
        assert_eq!(both.sidecar_paths.len(), 2);
        assert!(both.sidecar_paths[0].ends_with(".sources.md"));
        assert!(both.sidecar_paths[1].ends_with(".sources.json"));
        assert_eq!(both.mode_label, "PDF 文档");

        let none = export_pdf(
            &comp,
            &dir.join("none.pdf").to_string_lossy(),
            valid_pdf,
            false,
            false,
            false,
            None,
            &[],
        )
        .unwrap();
        assert!(none.sidecar_paths.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod a06 {
    use super::*;

    #[test]
    fn regression_safe_static_html_detects_scripts_handlers_and_external_refs() {
        let html = "<!doctype html><html><body onload='x()'><img src='https://cdn.example.invalid/a.png'><script>alert(1)</script></body></html>";
        let res = safe_static::sanitize_html_copy(html);
        assert!(res.removed_tags.contains(&"script".to_owned()));
        assert!(res.removed_external_refs >= 1);
        assert!(res.removed_handlers >= 1);
    }

    #[test]
    fn gap_real_export_preview_manifest_page_breaks_and_digest_reuse() {
        // 行为核验：分页、内联脚本、缺图、外链、版本变化失效 digest
        let doc1 = ArtifactDocument {
            id: "a-prev".into(),
            conversation_id: "c-prev".into(),
            r#type: ArtifactType::Html,
            title: "预检".into(),
            version_id: "v1".into(),
            version_number: 1,
            parent_version_id: None,
            source: "user".into(),
            message_id: None,
            language: None,
            content: r#"<html><body><script>1</script><img src="missing/a.png"><img src="https://cdn.invalid/x.png"></body></html>"#.into(),
            sha256: "a".repeat(64),
            change_summary: None,
            reverted_from_version_id: None,
            created_at: 1,
        };
        let p1 = inspect_export_preview_with_print_payload(
            &doc1,
            ArtifactExportMode::Pdf,
            &[800, 1600],
            &[],
            Some("<html><body>print payload</body></html>"),
        );
        assert_eq!(p1.page_count, 3);
        assert!(p1.has_inline_scripts);
        assert_eq!(p1.missing_images, vec!["missing/a.png"]);
        assert_eq!(p1.external_links, vec!["https://cdn.invalid/x.png"]);
        let mut doc2 = doc1.clone();
        doc2.version_id = "v2".into();
        let p2 = inspect_export_preview_with_print_payload(
            &doc2,
            ArtifactExportMode::Pdf,
            &[800, 1600],
            &[],
            Some("<html><body>print payload</body></html>"),
        );
        assert_ne!(p1.digest, p2.digest);
        // Same document version but a tampered/different print HTML must change the digest.
        let tampered = inspect_export_preview_with_print_payload(
            &doc1,
            ArtifactExportMode::Pdf,
            &[800, 1600],
            &[],
            Some("<html><body>tampered print payload</body></html>"),
        );
        assert_ne!(p1.digest, tampered.digest);
        let missing_payload = inspect_export_preview_with_print_payload(
            &doc1,
            ArtifactExportMode::Pdf,
            &[800, 1600],
            &[],
            None,
        );
        assert_ne!(p1.digest, missing_payload.digest);
    }
}
