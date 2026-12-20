//! File format sniffing from real magic bytes and container structure.
//!
//! Never trusts file extensions alone: renamed executables, macro-enabled Office
//! archives (`.xlsm`/`.docm`), encrypted OLE2 containers, HTML/SVG disguised as
//! images, and generic ZIP files are rejected explicitly.

use crate::attachments::zip_safe;
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AssetKind {
    Png,
    Jpeg,
    Webp,
    Text,
    Markdown,
    Csv,
    Pdf,
    Xlsx,
    Docx,
}

impl AssetKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Csv => "csv",
            Self::Pdf => "pdf",
            Self::Xlsx => "xlsx",
            Self::Docx => "docx",
        }
    }

    pub fn from_db(s: &str) -> AppResult<Self> {
        match s {
            "png" => Ok(Self::Png),
            "jpeg" => Ok(Self::Jpeg),
            "webp" => Ok(Self::Webp),
            "text" => Ok(Self::Text),
            "markdown" => Ok(Self::Markdown),
            "csv" => Ok(Self::Csv),
            "pdf" => Ok(Self::Pdf),
            "xlsx" => Ok(Self::Xlsx),
            "docx" => Ok(Self::Docx),
            other => Err(AppError::invalid(format!("未知附件类型：{other}"))),
        }
    }

    pub fn mime(&self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Text => "text/plain",
            Self::Markdown => "text/markdown",
            Self::Csv => "text/csv",
            Self::Pdf => "application/pdf",
            Self::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Self::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        }
    }

    /// Safe canonical extension used for content-addressed private storage.
    /// Never derived from user-supplied filenames.
    pub fn safe_extension(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Text => "txt",
            Self::Markdown => "md",
            Self::Csv => "csv",
            Self::Pdf => "pdf",
            Self::Xlsx => "xlsx",
            Self::Docx => "docx",
        }
    }

    pub fn is_image(&self) -> bool {
        matches!(self, Self::Png | Self::Jpeg | Self::Webp)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SniffResult {
    pub kind: AssetKind,
    pub mime: &'static str,
    pub warnings: Vec<String>,
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8] = b"\xFF\xD8\xFF";
const OLE2_MAGIC: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";
const ZIP_LOCAL_MAGIC: &[u8] = b"PK\x03\x04";
const ZIP_EMPTY_MAGIC: &[u8] = b"PK\x05\x06";
const ZIP_SPANNED_MAGIC: &[u8] = b"PK\x07\x08";

const BLOCKED_MACRO_EXTENSIONS: &[&str] = &[
    "xlsm", "xlsb", "xltm", "xlam", "docm", "dotm", "pptm", "potm", "ppam", "vba", "vbs",
];
const BLOCKED_LEGACY_OFFICE_EXTENSIONS: &[&str] = &["xls", "doc", "ppt", "xlt", "dot"];
const BLOCKED_EXEC_EXTENSIONS: &[&str] = &[
    "exe", "dll", "bat", "cmd", "ps1", "sh", "msi", "scr", "com", "js", "mjs", "cjs", "svg",
    "html", "htm", "xhtml", "xml",
];

fn extension_lower(filename: &str) -> String {
    filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename)
        .rsplit_once('.')
        .map(|(_, ext)| ext.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_executable_magic(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7FELF")
        || bytes.starts_with(b"#!")
        || bytes.starts_with(b"\xCA\xFE\xBA\xBE")
        || bytes.starts_with(b"\xFE\xED\xFA\xCE")
        || bytes.starts_with(b"\xFE\xED\xFA\xCF")
        || bytes.starts_with(b"\xCE\xFA\xED\xFE")
        || bytes.starts_with(b"\xCF\xFA\xED\xFE")
    {
        return true;
    }
    false
}

fn find_pdf_header(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(5).any(|w| w == b"%PDF-")
}

fn is_webp_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    // UTF-16LE / UTF-16BE BOM text is allowed (NUL bytes are normal in UTF-16).
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    // UTF-8 BOM or plain text: reject NUL bytes and excessive C0 control bytes.
    let sample = &bytes[..bytes.len().min(64 * 1024)];
    if sample.contains(&0) {
        return false;
    }
    let bad_ctrl = sample
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0C))
        .count();
    bad_ctrl * 100 <= sample.len() * 2
}

fn expected_kind_from_ext(ext: &str) -> Option<AssetKind> {
    match ext {
        "png" => Some(AssetKind::Png),
        "jpg" | "jpeg" => Some(AssetKind::Jpeg),
        "webp" => Some(AssetKind::Webp),
        "txt" | "log" => Some(AssetKind::Text),
        "md" | "markdown" => Some(AssetKind::Markdown),
        "csv" | "tsv" => Some(AssetKind::Csv),
        "pdf" => Some(AssetKind::Pdf),
        "xlsx" => Some(AssetKind::Xlsx),
        "docx" => Some(AssetKind::Docx),
        _ => None,
    }
}

/// Sniffs real file format from bytes and validates container safety for OOXML.
pub fn sniff_attachment(bytes: &[u8], original_name: &str) -> AppResult<SniffResult> {
    if bytes.is_empty() {
        return Err(AppError::invalid("附件内容为空，已拒绝导入"));
    }
    let ext = extension_lower(original_name);
    if BLOCKED_MACRO_EXTENSIONS.contains(&ext.as_str()) {
        return Err(AppError::invalid(format!(
            "不支持含宏或脚本的文档格式（.{ext}），请另存为只读 .xlsx 或 .docx"
        )));
    }
    if BLOCKED_EXEC_EXTENSIONS.contains(&ext.as_str()) {
        return Err(AppError::invalid(format!(
            "出于安全考虑，拒绝导入 .{ext} 文件作为附件（仅支持 PNG/JPEG/WebP、TXT/MD、CSV、PDF、XLSX、DOCX）"
        )));
    }

    let mut warnings = Vec::new();

    if is_executable_magic(bytes) {
        return Err(AppError::invalid("检测到可执行文件或脚本特征，已拒绝导入"));
    }

    let kind = if bytes.starts_with(PNG_MAGIC) {
        AssetKind::Png
    } else if bytes.starts_with(JPEG_MAGIC) {
        AssetKind::Jpeg
    } else if is_webp_magic(bytes) {
        AssetKind::Webp
    } else if find_pdf_header(bytes) {
        AssetKind::Pdf
    } else if bytes.starts_with(OLE2_MAGIC) {
        return Err(AppError::invalid(
            "不支持加密的 Office 文档或旧版二进制 .doc/.xls/.ppt 格式，请转换为未加密的 .xlsx/.docx/.pdf",
        ));
    } else if bytes.starts_with(ZIP_EMPTY_MAGIC) || bytes.starts_with(ZIP_SPANNED_MAGIC) {
        return Err(AppError::invalid("不支持空归档或分卷 ZIP 文件"));
    } else if bytes.starts_with(ZIP_LOCAL_MAGIC) {
        let entries = zip_safe::list_central_directory(bytes)?;
        let lower_names: Vec<String> = entries.iter().map(|e| e.name.to_ascii_lowercase()).collect();

        // Block any macro-enabled or VBA-bearing archive regardless of filename.
        let has_macro = lower_names.iter().any(|name| {
            name.contains("vbaproject")
                || name.contains("vbadata")
                || name.starts_with("xl/macrosheets/")
                || name.starts_with("xl/dialogsheets/")
                || name.ends_with(".bin") && name.contains("vba")
        });
        if has_macro {
            return Err(AppError::invalid(
                "检测到宏或 VBA 项目（已拦截），请移除宏后另存为 .xlsx 或 .docx",
            ));
        }

        // Reject external workbook links / OLE embeddings before deeper parsing.
        let has_external_link_part = lower_names.iter().any(|name| {
            name.starts_with("xl/externallinks/")
                || name.starts_with("xl/embeddings/")
                || name.starts_with("word/embeddings/")
                || name.contains("activex/")
        });
        if has_external_link_part {
            return Err(AppError::invalid(
                "检测到外部工作簿链接、OLE 嵌入对象或 ActiveX 控件，已拒绝导入",
            ));
        }

        let is_xlsx = lower_names.iter().any(|n| n == "xl/workbook.xml");
        let is_docx = lower_names.iter().any(|n| n == "word/document.xml");
        if is_xlsx && is_docx {
            return Err(AppError::invalid("OOXML 容器结构异常（同时包含工作簿与正文）"));
        } else if is_xlsx {
            if BLOCKED_LEGACY_OFFICE_EXTENSIONS.contains(&ext.as_str()) {
                warnings.push("文件扩展名与实际 XLSX 内容不符，已按只读 XLSX 处理".to_owned());
            }
            AssetKind::Xlsx
        } else if is_docx {
            if BLOCKED_LEGACY_OFFICE_EXTENSIONS.contains(&ext.as_str()) {
                warnings.push("文件扩展名与实际 DOCX 内容不符，已按只读 DOCX 处理".to_owned());
            }
            AssetKind::Docx
        } else {
            return Err(AppError::invalid(
                "不支持普通 ZIP 或其他未受支持的归档格式（仅支持只读 .xlsx 和 .docx）",
            ));
        }
    } else if looks_like_text(bytes) {
        // Reject files masquerading as binary/office formats with plain text contents.
        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "pdf" | "xlsx" | "docx"
        ) {
            return Err(AppError::invalid(format!(
                "文件内容为纯文本，与扩展名 .{ext} 不符，已拒绝导入"
            )));
        }
        match ext.as_str() {
            "md" | "markdown" => AssetKind::Markdown,
            "csv" | "tsv" => AssetKind::Csv,
            "txt" | "log" | "" => AssetKind::Text,
            other => {
                return Err(AppError::invalid(format!(
                    "不支持的文本扩展名（.{other}），请使用 .txt、.md 或 .csv"
                )));
            }
        }
    } else {
        return Err(AppError::invalid(
            "无法识别的文件格式（仅支持 PNG/JPEG/WebP、TXT/MD、CSV、文本 PDF、只读 XLSX、DOCX）",
        ));
    };

    if let Some(ext_kind) = expected_kind_from_ext(&ext) {
        if ext_kind != kind {
            // Note: text/md/csv won't trigger this because ext decides between them above.
            warnings.push(format!(
                "扩展名 .{ext} 与实际内容类型（{}）不一致，已按实际内容类型校验处理",
                kind.as_str()
            ));
        }
    }

    Ok(SniffResult {
        kind,
        mime: kind.mime(),
        warnings,
    })
}
