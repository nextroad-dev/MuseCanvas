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

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_store(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(data);
            let crc = hasher.finalize();
            let name_bytes = name.as_bytes();
            let size = data.len() as u32;
            let lfh_offset = out.len() as u32;

            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&lfh_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn asset_kind_string_db_mime_extension_and_image_flags() {
        let cases = [
            (AssetKind::Png, "png", "image/png", "png", true),
            (AssetKind::Jpeg, "jpeg", "image/jpeg", "jpg", true),
            (AssetKind::Webp, "webp", "image/webp", "webp", true),
            (AssetKind::Text, "text", "text/plain", "txt", false),
            (AssetKind::Markdown, "markdown", "text/markdown", "md", false),
            (AssetKind::Csv, "csv", "text/csv", "csv", false),
            (AssetKind::Pdf, "pdf", "application/pdf", "pdf", false),
            (
                AssetKind::Xlsx,
                "xlsx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "xlsx",
                false,
            ),
            (
                AssetKind::Docx,
                "docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                "docx",
                false,
            ),
        ];
        for (kind, s, mime, ext, is_image) in cases {
            assert_eq!(kind.as_str(), s);
            assert_eq!(kind.mime(), mime);
            assert_eq!(kind.safe_extension(), ext);
            assert_eq!(kind.is_image(), is_image);
            assert_eq!(AssetKind::from_db(s).unwrap(), kind);
        }
        assert!(AssetKind::from_db("bogus").is_err());
    }

    #[test]
    fn sniff_text_fallbacks_extensions_and_extension_content_mismatches() {
        assert!(sniff_attachment(&[], "a.txt").is_err());
        assert!(!looks_like_text(&[]));
        assert!(!looks_like_text(b"a\0b"));
        assert!(looks_like_text(b"\xFF\xFE\x41\x00"));

        assert_eq!(
            sniff_attachment(&[0xFF, 0xFE, 0x41, 0x00], "utf16.txt")
                .unwrap()
                .kind,
            AssetKind::Text
        );
        assert_eq!(
            sniff_attachment(&[0xFE, 0xFF, 0x00, 0x41], "utf16.md")
                .unwrap()
                .kind,
            AssetKind::Markdown
        );
        assert_eq!(
            sniff_attachment(b"# title", "notes.md").unwrap().kind,
            AssetKind::Markdown
        );
        assert_eq!(
            sniff_attachment(b"# title", "notes.markdown").unwrap().kind,
            AssetKind::Markdown
        );
        assert_eq!(
            sniff_attachment(b"a\tb", "data.tsv").unwrap().kind,
            AssetKind::Csv
        );
        assert_eq!(
            sniff_attachment(b"a,b", "data.csv").unwrap().kind,
            AssetKind::Csv
        );
        assert_eq!(
            sniff_attachment(b"plain", "README").unwrap().kind,
            AssetKind::Text
        );
        assert_eq!(
            sniff_attachment(b"log line", "run.log").unwrap().kind,
            AssetKind::Text
        );

        assert!(sniff_attachment(b"plain", "data.json").is_err());
        assert!(sniff_attachment(b"plain", "fake.png").is_err());
        assert!(sniff_attachment(&[0x00, 0x01, 0x02, 0x03], "binary.txt").is_err());

        let png = b"\x89PNG\r\n\x1a\nrest";
        let mismatch = sniff_attachment(png, "photo.jpg").unwrap();
        assert_eq!(mismatch.kind, AssetKind::Png);
        assert!(mismatch
            .warnings
            .iter()
            .any(|w| w.contains("与实际内容类型") && w.contains("jpg")));

        let unknown_ext = sniff_attachment(png, "blob.bin").unwrap();
        assert_eq!(unknown_ext.kind, AssetKind::Png);
        assert!(unknown_ext.warnings.is_empty());

        // JPEG magic recognized as Jpeg with a .png expected mismatch.
        let jpeg = b"\xFF\xD8\xFF\xE0rest";
        let mismatch = sniff_attachment(jpeg, "photo.png").unwrap();
        assert_eq!(mismatch.kind, AssetKind::Jpeg);
        assert!(mismatch.warnings.iter().any(|w| w.contains("png")));
    }

    #[test]
    fn sniff_zip_containers_reject_macros_external_links_ambiguity_and_generic_zip() {
        assert!(sniff_attachment(b"PK\x05\x06", "empty.xlsx")
            .unwrap_err()
            .message
            .contains("空归档"));
        assert!(sniff_attachment(b"PK\x07\x08", "split.xlsx")
            .unwrap_err()
            .message
            .contains("分卷"));

        let generic = zip_store(&[("hello.txt", b"hi")]);
        let err = sniff_attachment(&generic, "archive.xlsx").unwrap_err();
        assert!(err.message.contains("不支持普通 ZIP"));

        let macro_zip = zip_store(&[
            ("xl/workbook.xml", b"<workbook/>"),
            ("xl/vbaProject.bin", b"vba"),
        ]);
        assert!(sniff_attachment(&macro_zip, "a.xlsx")
            .unwrap_err()
            .message
            .contains("宏或 VBA"));

        let external_zip = zip_store(&[
            ("xl/workbook.xml", b"<workbook/>"),
            ("xl/externalLinks/externalLink1.xml", b"<link/>"),
        ]);
        assert!(sniff_attachment(&external_zip, "a.xlsx")
            .unwrap_err()
            .message
            .contains("外部工作簿链接"));

        let embeddings_zip = zip_store(&[
            ("word/document.xml", b"<doc/>"),
            ("word/embeddings/oleObject1.bin", b"ole"),
        ]);
        assert!(sniff_attachment(&embeddings_zip, "a.docx").is_err());

        let ambiguous = zip_store(&[
            ("xl/workbook.xml", b"<workbook/>"),
            ("word/document.xml", b"<doc/>"),
        ]);
        assert!(sniff_attachment(&ambiguous, "both.zip")
            .unwrap_err()
            .message
            .contains("结构异常"));

        let xlsx = zip_store(&[("xl/workbook.xml", b"<workbook/>")]);
        assert_eq!(sniff_attachment(&xlsx, "a.xlsx").unwrap().kind, AssetKind::Xlsx);
        let renamed_xls = sniff_attachment(&xlsx, "legacy.xls").unwrap();
        assert_eq!(renamed_xls.kind, AssetKind::Xlsx);
        assert!(renamed_xls
            .warnings
            .iter()
            .any(|w| w.contains("扩展名与实际 XLSX 内容不符")));

        let docx = zip_store(&[("word/document.xml", b"<doc/>")]);
        assert_eq!(sniff_attachment(&docx, "a.docx").unwrap().kind, AssetKind::Docx);
        let renamed_doc = sniff_attachment(&docx, "legacy.doc").unwrap();
        assert_eq!(renamed_doc.kind, AssetKind::Docx);
        assert!(renamed_doc
            .warnings
            .iter()
            .any(|w| w.contains("扩展名与实际 DOCX 内容不符")));
    }
}
