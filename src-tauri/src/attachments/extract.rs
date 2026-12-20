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
    let handle = tokio::task::spawn_blocking(move || {
        parse_preview_sync(&bytes, kind, &filename, Some(&task_token))
    });
    let result = tokio::time::timeout(PARSE_TIMEOUT, handle).await;
    registry.finish(&job_id);
    match result {
        Ok(Ok(inner)) => inner,
        Ok(Err(join_err)) => Err(AppError::internal(format!("后台解析任务异常：{join_err}"))),
        Err(_) => {
            token.cancel();
            Err(AppError::invalid(format!(
                "附件解析超时（超过 {} 秒），请缩小文件后重试",
                PARSE_TIMEOUT.as_secs()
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
