//! Unified offline extraction & preview dispatcher with cooperative cancellation
//! and per-job parse timeouts.

use crate::attachments::budget::{AttachmentLocator, SliceSelection};
use crate::attachments::limits::PARSE_TIMEOUT;
use crate::attachments::parse_csv::{self, CsvPreview};
use crate::attachments::parse_docx::{self, DocxPreview};
use crate::attachments::parse_image::{self, ImageMeta};
use crate::attachments::parse_pdf::{self, PdfPreview};
use crate::attachments::parse_text::{self, TextPreview};
use crate::attachments::parse_xlsx::{self, XlsxPreview};
use crate::attachments::sniff::AssetKind;
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AssetPreview {
    Image { meta: ImageMeta },
    Text { preview: TextPreview },
    Markdown { preview: TextPreview },
    Csv { preview: CsvPreview },
    Pdf { preview: PdfPreview },
    Xlsx { preview: XlsxPreview },
    Docx { preview: DocxPreview },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedSlice {
    pub locator: AttachmentLocator,
    pub is_image: bool,
    pub text_content: Option<String>,
    pub char_count: usize,
    pub image_bytes: usize,
    pub warnings: Vec<String>,
}

/// Tracks active background parse jobs so users can cancel slow/large imports cleanly.
#[derive(Default)]
pub struct ParseRegistry {
    tokens: Mutex<HashMap<String, CancellationToken>>,
}

impl ParseRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, job_id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut map) = self.tokens.lock() {
            map.insert(job_id.to_owned(), token.clone());
        }
        token
    }

    pub fn cancel(&self, job_id: &str) -> bool {
        let prefix = format!("{job_id}:");
        let mut cancelled = false;
        if let Ok(map) = self.tokens.lock() {
            for (key, tok) in map.iter() {
                if key == job_id || key.starts_with(&prefix) {
                    tok.cancel();
                    cancelled = true;
                }
            }
        }
        cancelled
    }

    pub fn finish(&self, job_id: &str) {
        if let Ok(mut map) = self.tokens.lock() {
            map.remove(job_id);
        }
    }
}

/// Synchronous preview builder (runs inside `spawn_blocking` or unit tests).
pub fn parse_preview_sync(
    bytes: &[u8],
    kind: AssetKind,
    filename: &str,
    cancel: Option<&CancellationToken>,
) -> AppResult<AssetPreview> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(AppError::invalid("附件解析已取消"));
    }
    match kind {
        AssetKind::Png | AssetKind::Jpeg | AssetKind::Webp => Ok(AssetPreview::Image {
            meta: parse_image::parse_image_meta(bytes, kind)?,
        }),
        AssetKind::Text => Ok(AssetPreview::Text {
            preview: parse_text::parse_preview(bytes, false, 20)?,
        }),
        AssetKind::Markdown => Ok(AssetPreview::Markdown {
            preview: parse_text::parse_preview(bytes, true, 20)?,
        }),
        AssetKind::Csv => Ok(AssetPreview::Csv {
            preview: parse_csv::parse_preview(bytes, filename, 10, cancel)?,
        }),
        AssetKind::Pdf => Ok(AssetPreview::Pdf {
            preview: parse_pdf::parse_preview(bytes, cancel)?,
        }),
        AssetKind::Xlsx => Ok(AssetPreview::Xlsx {
            preview: parse_xlsx::parse_preview(bytes, 10, cancel)?,
        }),
        AssetKind::Docx => Ok(AssetPreview::Docx {
            preview: parse_docx::parse_preview(bytes, 10, cancel)?,
        }),
    }
}

/// Background preview parser enforcing `PARSE_TIMEOUT` and cooperative cancellation.
pub async fn parse_preview_background(
    registry: Arc<ParseRegistry>,
    job_id: String,
    bytes: Vec<u8>,
    kind: AssetKind,
    filename: String,
) -> AppResult<AssetPreview> {
    let token = registry.register(&job_id);
    let task_token = token.clone();
    parse_preview_background_with(
        registry,
        job_id,
        token,
        PARSE_TIMEOUT,
        move || parse_preview_sync(&bytes, kind, &filename, Some(&task_token)),
    )
    .await
}

async fn parse_preview_background_with<F>(
    registry: Arc<ParseRegistry>,
    job_id: String,
    token: CancellationToken,
    timeout: std::time::Duration,
    parse: F,
) -> AppResult<AssetPreview>
where
    F: FnOnce() -> AppResult<AssetPreview> + Send + 'static,
{
    let handle = tokio::task::spawn_blocking(parse);
    let result = tokio::time::timeout(timeout, handle).await;
    registry.finish(&job_id);
    match result {
        Ok(Ok(inner)) => inner,
        Ok(Err(join_err)) => Err(AppError::internal(format!("后台解析任务异常：{join_err}"))),
        Err(_) => {
            token.cancel();
            Err(AppError::invalid(format!(
                "附件解析超时（超过 {} 秒），请缩小文件后重试",
                timeout.as_secs()
            )))
        }
    }
}

/// Extracts an explicit user-selected slice from validated attachment bytes.
/// NEVER silently truncates.
pub fn extract_slice_sync(
    bytes: &[u8],
    kind: AssetKind,
    filename: &str,
    selection: &SliceSelection,
    cancel: Option<&CancellationToken>,
) -> AppResult<ExtractedSlice> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(AppError::invalid("附件提取已取消"));
    }
    match (kind, selection) {
        (AssetKind::Png | AssetKind::Jpeg | AssetKind::Webp, SliceSelection::ImageFull { .. }) => {
            let meta = parse_image::parse_image_meta(bytes, kind)?;
            Ok(ExtractedSlice {
                locator: AttachmentLocator {
                    kind: kind.as_str().to_owned(),
                    page_start: None,
                    page_end: None,
                    sheet_index: None,
                    sheet_name: None,
                    row_start: None,
                    row_end: None,
                    col_start: None,
                    col_end: None,
                    line_start: None,
                    line_end: None,
                    para_start: None,
                    para_end: None,
                    width: Some(meta.width),
                    height: Some(meta.height),
                },
                is_image: true,
                text_content: None,
                char_count: 0,
                image_bytes: bytes.len(),
                warnings: Vec::new(),
            })
        }
        (AssetKind::Text | AssetKind::Markdown, SliceSelection::TextLines { start_line, end_line }) => {
            let slice = parse_text::extract_line_range(bytes, *start_line, *end_line)?;
            Ok(ExtractedSlice {
                locator: AttachmentLocator {
                    kind: kind.as_str().to_owned(),
                    page_start: None,
                    page_end: None,
                    sheet_index: None,
                    sheet_name: None,
                    row_start: None,
                    row_end: None,
                    col_start: None,
                    col_end: None,
                    line_start: Some(slice.start_line),
                    line_end: Some(slice.end_line),
                    para_start: None,
                    para_end: None,
                    width: None,
                    height: None,
                },
                is_image: false,
                text_content: Some(slice.content),
                char_count: slice.char_count,
                image_bytes: 0,
                warnings: Vec::new(),
            })
        }
        (AssetKind::Csv, SliceSelection::CsvRange { row_start, row_end, col_start, col_end }) => {
            let slice = parse_csv::extract_slice(
                bytes, filename, *row_start, *row_end, *col_start, *col_end, cancel,
            )?;
            let chars = slice.markdown_table.chars().count();
            Ok(ExtractedSlice {
                locator: AttachmentLocator {
                    kind: kind.as_str().to_owned(),
                    page_start: None,
                    page_end: None,
                    sheet_index: None,
                    sheet_name: None,
                    row_start: Some(slice.row_start),
                    row_end: Some(slice.row_end),
                    col_start: Some(slice.col_start),
                    col_end: Some(slice.col_end),
                    line_start: None,
                    line_end: None,
                    para_start: None,
                    para_end: None,
                    width: None,
                    height: None,
                },
                is_image: false,
                text_content: Some(slice.markdown_table),
                char_count: chars,
                image_bytes: 0,
                warnings: slice.warnings,
            })
        }
        (AssetKind::Pdf, SliceSelection::PdfPages { page_start, page_end }) => {
            let slice = parse_pdf::extract_page_range(bytes, *page_start, *page_end, cancel)?;
            Ok(ExtractedSlice {
                locator: AttachmentLocator {
                    kind: kind.as_str().to_owned(),
                    page_start: Some(slice.page_start),
                    page_end: Some(slice.page_end),
                    sheet_index: None,
                    sheet_name: None,
                    row_start: None,
                    row_end: None,
                    col_start: None,
                    col_end: None,
                    line_start: None,
                    line_end: None,
                    para_start: None,
                    para_end: None,
                    width: None,
                    height: None,
                },
                is_image: false,
                text_content: Some(slice.content),
                char_count: slice.char_count,
                image_bytes: 0,
                warnings: slice.warnings,
            })
        }
        (
            AssetKind::Xlsx,
            SliceSelection::XlsxRange {
                sheet_index,
                row_start,
                row_end,
                col_start,
                col_end,
            },
        ) => {
            let slice = parse_xlsx::extract_sheet_slice(
                bytes,
                *sheet_index,
                *row_start,
                *row_end,
                *col_start,
                *col_end,
                cancel,
            )?;
            let chars = slice.markdown_table.chars().count();
            Ok(ExtractedSlice {
                locator: AttachmentLocator {
                    kind: kind.as_str().to_owned(),
                    page_start: None,
                    page_end: None,
                    sheet_index: Some(slice.sheet_index),
                    sheet_name: Some(slice.sheet_name),
                    row_start: Some(slice.row_start),
                    row_end: Some(slice.row_end),
                    col_start: Some(slice.col_start),
                    col_end: Some(slice.col_end),
                    line_start: None,
                    line_end: None,
                    para_start: None,
                    para_end: None,
                    width: None,
                    height: None,
                },
                is_image: false,
                text_content: Some(slice.markdown_table),
                char_count: chars,
                image_bytes: 0,
                warnings: slice.warnings,
            })
        }
        (AssetKind::Docx, SliceSelection::DocxParagraphs { para_start, para_end }) => {
            let slice = parse_docx::extract_paragraph_range(bytes, *para_start, *para_end, cancel)?;
            let chars = slice.content.chars().count();
            Ok(ExtractedSlice {
                locator: AttachmentLocator {
                    kind: kind.as_str().to_owned(),
                    page_start: None,
                    page_end: None,
                    sheet_index: None,
                    sheet_name: None,
                    row_start: None,
                    row_end: None,
                    col_start: None,
                    col_end: None,
                    line_start: None,
                    line_end: None,
                    para_start: Some(slice.para_start),
                    para_end: Some(slice.para_end),
                    width: None,
                    height: None,
                },
                is_image: false,
                text_content: Some(slice.content),
                char_count: chars,
                image_bytes: 0,
                warnings: slice.warnings,
            })
        }
        _ => Err(AppError::invalid(format!(
            "选取范围类型与附件格式（{}）不匹配",
            kind.as_str()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::parse_pdf::PdfParseStatus;

    // ---------------------------------------------------------------- minimal fixtures

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(data);
            let crc = hasher.finalize();
            let lfh_offset = out.len() as u32;
            let name_bytes = name.as_bytes();
            let size = data.len() as u32;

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

    fn build_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.push(8);
        ihdr.push(6);
        ihdr.push(0);
        ihdr.push(0);
        ihdr.push(0);
        let mut h = crc32fast::Hasher::new();
        h.update(&ihdr);
        out.extend_from_slice(&ihdr);
        out.extend_from_slice(&h.finalize().to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IEND\xAE\x42\x60\x82");
        out
    }

    fn build_minimal_pdf() -> Vec<u8> {
        let stream = b"BT /F1 12 Tf (Hello PDF) Tj ET";
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");
        out.extend_from_slice(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
        out.extend_from_slice(b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n");
        out.extend_from_slice(b"3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n");
        out.extend_from_slice(
            format!("4 0 obj << /Length {} >> stream\n", stream.len()).as_bytes(),
        );
        out.extend_from_slice(stream);
        out.extend_from_slice(b"\nendstream endobj\n");
        out.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
        out
    }

    fn build_minimal_xlsx() -> Vec<u8> {
        let ct = br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let wb = br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let sheet1 = br#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Name</t></is></c><c r="B1" t="inlineStr"><is><t>Value</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Alpha</t></is></c><c r="B2"><v>42</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>Beta</t></is></c><c r="B3"><f>SUM(B2:B2)</f><v>42</v></c></row></sheetData></worksheet>"#;
        build_stored_zip(&[
            ("[Content_Types].xml", ct),
            ("xl/workbook.xml", wb),
            ("xl/_rels/workbook.xml.rels", wb_rels),
            ("xl/worksheets/sheet1.xml", sheet1),
        ])
    }

    fn build_minimal_docx() -> Vec<u8> {
        let ct = br#"<?xml version="1.0" encoding="UTF-8"?><Types><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let doc = br#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>First paragraph</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph</w:t></w:r></w:p></w:body></w:document>"#;
        build_stored_zip(&[
            ("[Content_Types].xml", ct),
            ("word/document.xml", doc),
        ])
    }

    // ---------------------------------------------------------------- ParseRegistry

    #[test]
    fn parse_registry_register_cancel_prefix_and_finish() {
        let registry = ParseRegistry::new();
        let direct = registry.register("job-1");
        let child = registry.register("job-1:chunk");
        let sibling = registry.register("job-10");
        let removed = registry.register("job-2");

        assert!(!direct.is_cancelled());
        assert!(registry.cancel("job-1"));
        assert!(direct.is_cancelled());
        assert!(child.is_cancelled(), "prefix child job must be cancelled");
        assert!(!sibling.is_cancelled(), "similar prefix must not be cancelled");
        assert!(!removed.is_cancelled());

        // Finishing removes the token so a subsequent cancel no longer finds it.
        registry.finish("job-2");
        assert!(!registry.cancel("job-2"));

        // Unknown jobs simply report false; prefix cancel on already-cancelled tokens is idempotent.
        assert!(!registry.cancel("missing"));
        assert!(registry.cancel("job-1:chunk"));
        assert!(child.is_cancelled());
        assert!(!sibling.is_cancelled());
    }

    // ---------------------------------------------------------------- parse_preview_sync

    #[test]
    fn parse_preview_sync_dispatches_all_supported_kinds() {
        match parse_preview_sync(b"hello\nworld", AssetKind::Text, "a.txt", None).unwrap() {
            AssetPreview::Text { preview } => {
                assert_eq!(preview.encoding, "UTF-8");
                assert_eq!(preview.total_lines, 2);
                assert_eq!(preview.sample_lines, vec!["hello", "world"]);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let md = b"# Title\n\nBody";
        match parse_preview_sync(md, AssetKind::Markdown, "a.md", None).unwrap() {
            AssetPreview::Markdown { preview } => {
                assert_eq!(preview.headings.len(), 1);
                assert_eq!(preview.headings[0].title, "Title");
                assert_eq!(preview.headings[0].level, 1);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let csv = b"name,amount\nAlpha,10\n=SUM(B2:B2),20\n";
        match parse_preview_sync(csv, AssetKind::Csv, "data.csv", None).unwrap() {
            AssetPreview::Csv { preview } => {
                assert_eq!(preview.delimiter, "comma");
                assert_eq!(preview.total_rows, 3);
                assert_eq!(preview.headers, vec!["name", "amount"]);
                assert_eq!(preview.sample_rows.len(), 2);
                assert_eq!(preview.formula_literal_count, 1);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let png = build_png(12, 8);
        match parse_preview_sync(&png, AssetKind::Png, "pic.png", None).unwrap() {
            AssetPreview::Image { meta } => {
                assert_eq!((meta.width, meta.height), (12, 8));
                assert_eq!(meta.mime, "image/png");
                assert_eq!(meta.size_bytes, png.len() as u64);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let pdf = build_minimal_pdf();
        match parse_preview_sync(&pdf, AssetKind::Pdf, "doc.pdf", None).unwrap() {
            AssetPreview::Pdf { preview } => {
                assert_eq!(preview.status, PdfParseStatus::Ok);
                assert_eq!(preview.page_count, 1);
                assert!(preview.total_chars > 0);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let xlsx = build_minimal_xlsx();
        match parse_preview_sync(&xlsx, AssetKind::Xlsx, "book.xlsx", None).unwrap() {
            AssetPreview::Xlsx { preview } => {
                assert_eq!(preview.sheets.len(), 1);
                assert_eq!(preview.sheets[0].name, "Sheet1");
                assert_eq!(preview.formula_cell_count, 1);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let docx = build_minimal_docx();
        match parse_preview_sync(&docx, AssetKind::Docx, "doc.docx", None).unwrap() {
            AssetPreview::Docx { preview } => {
                assert_eq!(preview.total_paragraphs, 2);
                assert_eq!(preview.sample_paragraphs[0].text, "First paragraph");
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }

    #[test]
    fn parse_preview_sync_propagates_errors_and_honors_cancel_token() {
        // Invalid magic/header for image, PDF, XLSX, DOCX and malformed text bytes all surface as errors.
        assert!(parse_preview_sync(b"not a png", AssetKind::Png, "a.png", None).is_err());
        assert!(parse_preview_sync(b"not a pdf", AssetKind::Pdf, "a.pdf", None).is_err());
        assert!(parse_preview_sync(b"not a zip", AssetKind::Xlsx, "a.xlsx", None).is_err());
        assert!(parse_preview_sync(b"not a zip", AssetKind::Docx, "a.docx", None).is_err());
        let nul_err =
            parse_preview_sync(b"hello\0world", AssetKind::Text, "a.txt", None).unwrap_err();
        assert!(nul_err.message.contains("空字符"));
        let csv_err = parse_preview_sync(b"a,\"unterminated", AssetKind::Csv, "a.csv", None)
            .unwrap_err();
        assert!(csv_err.message.contains("引号未闭合"));

        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = parse_preview_sync(b"hello", AssetKind::Text, "a.txt", Some(&cancel))
            .unwrap_err();
        assert!(err.message.contains("附件解析已取消"));
    }

    #[tokio::test]
    async fn parse_preview_background_cleans_registry_on_success_and_failure() {
        let registry = Arc::new(ParseRegistry::new());

        let ok = parse_preview_background(
            registry.clone(),
            "job-ok".to_owned(),
            b"hello background".to_vec(),
            AssetKind::Text,
            "a.txt".to_owned(),
        )
        .await
        .unwrap();
        match ok {
            AssetPreview::Text { preview } => assert_eq!(preview.sample_lines[0], "hello background"),
            other => panic!("unexpected preview: {other:?}"),
        }
        assert!(!registry.cancel("job-ok"), "finished job must be removed");

        let err = parse_preview_background(
            registry.clone(),
            "job-fail".to_owned(),
            b"broken".to_vec(),
            AssetKind::Png,
            "bad.png".to_owned(),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("PNG"));
        assert!(!registry.cancel("job-fail"), "failed job must be removed");
    }

    // ---------------------------------------------------------------- extract_slice_sync

    #[test]
    fn extract_slice_sync_supports_text_csv_pdf_xlsx_docx_and_images() {
        let text_bytes = b"one\ntwo\nthree";
        let text = extract_slice_sync(
            text_bytes,
            AssetKind::Text,
            "a.txt",
            &SliceSelection::TextLines {
                start_line: 2,
                end_line: 3,
            },
            None,
        )
        .unwrap();
        assert_eq!(text.locator.kind, "text");
        assert_eq!(text.locator.line_start, Some(2));
        assert_eq!(text.locator.line_end, Some(3));
        assert_eq!(text.text_content.as_deref(), Some("two\nthree"));
        assert_eq!(text.char_count, "two\nthree".chars().count());
        assert!(!text.is_image);
        assert_eq!(text.image_bytes, 0);
        assert!(text.warnings.is_empty());

        let markdown = extract_slice_sync(
            b"# Heading\nbody",
            AssetKind::Markdown,
            "a.md",
            &SliceSelection::TextLines {
                start_line: 1,
                end_line: 1,
            },
            None,
        )
        .unwrap();
        assert_eq!(markdown.locator.kind, "markdown");
        assert_eq!(markdown.text_content.as_deref(), Some("# Heading"));

        let png = build_png(16, 10);
        let image = extract_slice_sync(
            &png,
            AssetKind::Png,
            "pic.png",
            &SliceSelection::ImageFull { detail: None },
            None,
        )
        .unwrap();
        assert!(image.is_image);
        assert_eq!(image.locator.kind, "png");
        assert_eq!(image.locator.width, Some(16));
        assert_eq!(image.locator.height, Some(10));
        assert_eq!(image.image_bytes, png.len());
        assert_eq!(image.text_content, None);
        assert_eq!(image.char_count, 0);

        let csv = b"name,amount\nAlpha,10\nBeta,=SUM(B2:B2)\n";
        let table = extract_slice_sync(
            csv,
            AssetKind::Csv,
            "data.csv",
            &SliceSelection::CsvRange {
                row_start: 2,
                row_end: 3,
                col_start: 1,
                col_end: 2,
            },
            None,
        )
        .unwrap();
        assert_eq!(table.locator.kind, "csv");
        assert_eq!(table.locator.row_start, Some(2));
        assert_eq!(table.locator.row_end, Some(3));
        assert_eq!(table.locator.col_start, Some(1));
        assert_eq!(table.locator.col_end, Some(2));
        let md_table = table.text_content.as_deref().unwrap();
        assert!(md_table.contains("Alpha"));
        assert!(md_table.contains("=SUM(B2:B2)"));
        assert_eq!(table.char_count, md_table.chars().count());
        assert!(table.warnings.iter().any(|w| w.contains("公式")));
        assert!(!table.is_image);

        let pdf_bytes = build_minimal_pdf();
        let pdf = extract_slice_sync(
            &pdf_bytes,
            AssetKind::Pdf,
            "doc.pdf",
            &SliceSelection::PdfPages {
                page_start: 1,
                page_end: 1,
            },
            None,
        )
        .unwrap();
        assert_eq!(pdf.locator.kind, "pdf");
        assert_eq!(pdf.locator.page_start, Some(1));
        assert_eq!(pdf.locator.page_end, Some(1));
        let pdf_content = pdf.text_content.as_deref().unwrap();
        assert!(pdf_content.contains("Hello PDF"));
        assert_eq!(pdf.char_count, pdf_content.chars().count());

        let xlsx_bytes = build_minimal_xlsx();
        let xlsx = extract_slice_sync(
            &xlsx_bytes,
            AssetKind::Xlsx,
            "book.xlsx",
            &SliceSelection::XlsxRange {
                sheet_index: 0,
                row_start: 1,
                row_end: 2,
                col_start: 1,
                col_end: 2,
            },
            None,
        )
        .unwrap();
        assert_eq!(xlsx.locator.kind, "xlsx");
        assert_eq!(xlsx.locator.sheet_index, Some(0));
        assert_eq!(xlsx.locator.sheet_name.as_deref(), Some("Sheet1"));
        assert_eq!(xlsx.locator.row_start, Some(1));
        assert_eq!(xlsx.locator.row_end, Some(2));
        let xlsx_table = xlsx.text_content.as_deref().unwrap();
        assert!(xlsx_table.contains("Alpha"));
        assert!(xlsx_table.contains("42"));
        assert_eq!(xlsx.char_count, xlsx_table.chars().count());

        let docx_bytes = build_minimal_docx();
        let docx = extract_slice_sync(
            &docx_bytes,
            AssetKind::Docx,
            "doc.docx",
            &SliceSelection::DocxParagraphs {
                para_start: 1,
                para_end: 2,
            },
            None,
        )
        .unwrap();
        assert_eq!(docx.locator.kind, "docx");
        assert_eq!(docx.locator.para_start, Some(1));
        assert_eq!(docx.locator.para_end, Some(2));
        let docx_content = docx.text_content.as_deref().unwrap();
        assert!(docx_content.contains("First paragraph"));
        assert!(docx_content.contains("Second paragraph"));
        assert_eq!(docx.char_count, docx_content.chars().count());
    }

    #[test]
    fn extract_slice_sync_rejects_mismatched_ranges_cancel_and_bad_inputs() {
        let mismatch = extract_slice_sync(
            b"hello",
            AssetKind::Text,
            "a.txt",
            &SliceSelection::ImageFull { detail: None },
            None,
        )
        .unwrap_err();
        assert!(mismatch.message.contains("不匹配"));
        assert!(mismatch.message.contains("text"));

        let mismatch_image = extract_slice_sync(
            &build_png(4, 4),
            AssetKind::Png,
            "a.png",
            &SliceSelection::TextLines {
                start_line: 1,
                end_line: 1,
            },
            None,
        )
        .unwrap_err();
        assert!(mismatch_image.message.contains("不匹配"));

        let cancel = CancellationToken::new();
        cancel.cancel();
        let cancelled = extract_slice_sync(
            &build_png(4, 4),
            AssetKind::Png,
            "a.png",
            &SliceSelection::ImageFull { detail: None },
            Some(&cancel),
        )
        .unwrap_err();
        assert!(cancelled.message.contains("附件提取已取消"));

        // Propagated validation/parse errors for each kind.
        assert!(extract_slice_sync(
            b"not a png",
            AssetKind::Png,
            "a.png",
            &SliceSelection::ImageFull { detail: None },
            None,
        )
        .is_err());
        assert!(extract_slice_sync(
            b"one\ntwo",
            AssetKind::Text,
            "a.txt",
            &SliceSelection::TextLines {
                start_line: 0,
                end_line: 1,
            },
            None,
        )
        .is_err());
        assert!(extract_slice_sync(
            b"a,b\n1,2\n",
            AssetKind::Csv,
            "a.csv",
            &SliceSelection::CsvRange {
                row_start: 1,
                row_end: 1,
                col_start: 0,
                col_end: 1,
            },
            None,
        )
        .is_err());
        assert!(extract_slice_sync(
            b"not a pdf",
            AssetKind::Pdf,
            "a.pdf",
            &SliceSelection::PdfPages {
                page_start: 1,
                page_end: 1,
            },
            None,
        )
        .is_err());
        assert!(extract_slice_sync(
            b"not a zip",
            AssetKind::Xlsx,
            "a.xlsx",
            &SliceSelection::XlsxRange {
                sheet_index: 0,
                row_start: 1,
                row_end: 1,
                col_start: 1,
                col_end: 1,
            },
            None,
        )
        .is_err());
        assert!(extract_slice_sync(
            b"not a zip",
            AssetKind::Docx,
            "a.docx",
            &SliceSelection::DocxParagraphs {
                para_start: 1,
                para_end: 1,
            },
            None,
        )
        .is_err());
    }

    #[test]
    fn parse_registry_handles_poisoned_lock_without_panicking() {
        let registry = ParseRegistry::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = registry.tokens.lock().unwrap();
            panic!("poison registry lock");
        }));
        let token = registry.register("job-poison");
        assert!(!token.is_cancelled());
        assert!(!registry.cancel("job-poison"));
        registry.finish("job-poison");
    }

    #[tokio::test]
    async fn background_parser_reports_join_error_and_timeout_and_cleans_registry() {
        let registry = Arc::new(ParseRegistry::new());

        let join_err = parse_preview_background_with(
            registry.clone(),
            "join-fail".to_owned(),
            CancellationToken::new(),
            PARSE_TIMEOUT,
            || -> AppResult<AssetPreview> { panic!("simulated blocking panic") },
        )
        .await
        .unwrap_err();
        assert!(join_err.message.contains("后台解析任务异常"));
        assert!(!registry.cancel("join-fail"));

        let timeout_token = CancellationToken::new();
        let timeout_err = parse_preview_background_with(
            registry.clone(),
            "timeout-job".to_owned(),
            timeout_token.clone(),
            std::time::Duration::from_millis(10),
            || -> AppResult<AssetPreview> {
                std::thread::sleep(std::time::Duration::from_millis(100));
                Err(AppError::invalid("late result"))
            },
        )
        .await
        .unwrap_err();
        assert!(timeout_err.message.contains("附件解析超时"));
        assert!(timeout_token.is_cancelled());
        assert!(!registry.cancel("timeout-job"));
    }
}
