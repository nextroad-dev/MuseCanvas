//! Read-only DOCX paragraph & table extractor (offline, zero macros/external links/XXE).

use crate::attachments::limits::{MAX_DOCX_PARAGRAPHS, MAX_DOCX_TABLES, MAX_DOCX_TABLE_CELLS};
use crate::attachments::parse_xlsx::unescape_builtin_entity;
use crate::attachments::xml_safe::{
    attr_value, local_name, parse_and_validate_rels, safe_reader, validate_content_types, XmlGuard,
};
use crate::attachments::zip_safe::SafeZipReader;
use crate::contract::{AppError, AppResult};
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxParagraph {
    /// 1-based paragraph index across document body.
    pub index: usize,
    pub heading_level: Option<u8>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxPreview {
    pub total_paragraphs: usize,
    pub total_chars: usize,
    pub table_count: usize,
    pub headings: Vec<DocxParagraph>,
    pub sample_paragraphs: Vec<DocxParagraph>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocxSlice {
    pub para_start: usize,
    pub para_end: usize,
    pub total_paragraphs: usize,
    pub paragraphs: Vec<DocxParagraph>,
    pub content: String,
    pub warnings: Vec<String>,
}

fn heading_from_style(style: &str) -> Option<u8> {
    let lower = style.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("heading") {
        let num = rest.trim().parse::<u8>().ok()?;
        if (1..=6).contains(&num) {
            return Some(num);
        }
    }
    if lower == "title" {
        return Some(1);
    }
    if lower == "subtitle" {
        return Some(2);
    }
    None
}

fn extract_all_paragraphs(
    bytes: &[u8],
    cancel: Option<&CancellationToken>,
) -> AppResult<(Vec<DocxParagraph>, usize, Vec<String>)> {
    let mut warnings = Vec::new();
    let mut zip = SafeZipReader::open(bytes)?;

    if let Some(ct) = zip.read_entry_utf8_ci("[Content_Types].xml")? {
        validate_content_types(&ct, "[Content_Types].xml")?;
    }
    let rels_names: Vec<String> = zip
        .entries()
        .iter()
        .filter(|e| e.name.to_ascii_lowercase().ends_with(".rels"))
        .map(|e| e.name.clone())
        .collect();
    for rels_name in rels_names {
        if let Some(xml) = zip.read_entry_utf8_ci(&rels_name)? {
            parse_and_validate_rels(&xml, &rels_name, &mut warnings)?;
        }
    }

    let doc_xml = zip
        .read_entry_utf8_ci("word/document.xml")?
        .ok_or_else(|| AppError::invalid("DOCX 缺少 word/document.xml"))?;

    let mut reader = safe_reader(&doc_xml, "word/document.xml")?;
    let mut guard = XmlGuard::default();
    let mut buf = Vec::new();

    let mut paragraphs: Vec<DocxParagraph> = Vec::new();
    let mut table_count = 0usize;
    let mut table_cells = 0usize;
    let mut in_p = false;
    let mut in_t = false;
    let mut in_del = false; // Ignore tracked deletion text (<w:del>).
    let mut current_heading: Option<u8> = None;
    let mut current_text = String::new();

    loop {
        guard.tick("word/document.xml")?;
        if let Some(tok) = cancel {
            if guard.events & 0x0FFF == 0 && tok.is_cancelled() {
                return Err(AppError::invalid("DOCX 解析已取消"));
            }
        }
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                guard.enter("word/document.xml")?;
                match local_name(e.name().as_ref()) {
                    "p" => {
                        in_p = true;
                        current_heading = None;
                        current_text.clear();
                    }
                    "pStyle" if in_p => {
                        if let Some(val) = attr_value(&e, "val")? {
                            current_heading = heading_from_style(&val);
                        }
                    }
                    "t" if in_p && !in_del => in_t = true,
                    "del" => in_del = true,
                    "tbl" => {
                        table_count += 1;
                        if table_count > MAX_DOCX_TABLES {
                            return Err(AppError::invalid(format!(
                                "DOCX 表格数量超过安全上限（最大 {MAX_DOCX_TABLES}）"
                            )));
                        }
                    }
                    "tc" => {
                        table_cells += 1;
                        if table_cells > MAX_DOCX_TABLE_CELLS {
                            return Err(AppError::invalid(format!(
                                "DOCX 表格单元格数量超过安全上限（最大 {MAX_DOCX_TABLE_CELLS}）"
                            )));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                "pStyle" if in_p => {
                    if let Some(val) = attr_value(&e, "val")? {
                        current_heading = heading_from_style(&val);
                    }
                }
                "tab" if in_p && !in_del => current_text.push('\t'),
                "br" | "cr" if in_p && !in_del => current_text.push('\n'),
                _ => {}
            },
            Ok(Event::Text(e)) if in_p && in_t && !in_del => {
                current_text.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_p && in_t && !in_del => {
                current_text.push_str(&unescape_builtin_entity(e.as_ref())?);
            }
            Ok(Event::End(e)) => {
                guard.leave();
                match local_name(e.name().as_ref()) {
                    "t" => in_t = false,
                    "del" => in_del = false,
                    "p" if in_p => {
                        in_p = false;
                        let trimmed = current_text.trim().to_owned();
                        if !trimmed.is_empty() {
                            if paragraphs.len() >= MAX_DOCX_PARAGRAPHS {
                                return Err(AppError::invalid(format!(
                                    "DOCX 段落数量超过安全上限（最大 {MAX_DOCX_PARAGRAPHS}）"
                                )));
                            }
                            paragraphs.push(DocxParagraph {
                                index: paragraphs.len() + 1,
                                heading_level: current_heading,
                                text: trimmed,
                            });
                        }
                        current_text.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(AppError::invalid(format!("document.xml 解析失败：{e}"))),
            _ => {}
        }
        buf.clear();
    }

    Ok((paragraphs, table_count, warnings))
}

pub fn parse_preview(
    bytes: &[u8],
    sample_limit: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<DocxPreview> {
    let (paragraphs, table_count, warnings) = extract_all_paragraphs(bytes, cancel)?;
    let total_chars = paragraphs.iter().map(|p| p.text.chars().count()).sum();
    let headings = paragraphs
        .iter()
        .filter(|p| p.heading_level.is_some())
        .cloned()
        .collect();
    let sample_paragraphs = paragraphs
        .iter()
        .take(sample_limit.max(1))
        .cloned()
        .collect();
    Ok(DocxPreview {
        total_paragraphs: paragraphs.len(),
        total_chars,
        table_count,
        headings,
        sample_paragraphs,
        warnings,
    })
}

pub fn extract_paragraph_range(
    bytes: &[u8],
    para_start: usize,
    para_end: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<DocxSlice> {
    if para_start == 0 || para_end < para_start {
        return Err(AppError::invalid(format!(
            "DOCX 段落范围无效：{para_start}-{para_end}（从 1 开始）"
        )));
    }
    let (paragraphs, _tables, warnings) = extract_all_paragraphs(bytes, cancel)?;
    let total = paragraphs.len();
    if total == 0 {
        return Err(AppError::invalid("DOCX 未包含可提取正文段落"));
    }
    if para_start > total {
        return Err(AppError::invalid(format!(
            "起始段落 {para_start} 超出总段落数 {total}"
        )));
    }
    let actual_end = para_end.min(total);
    let selected: Vec<DocxParagraph> = paragraphs[para_start - 1..actual_end].to_vec();
    let content = selected
        .iter()
        .map(|p| match p.heading_level {
            Some(lvl) => format!("{} {}", "#".repeat(lvl as usize), p.text),
            None => p.text.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n\n");

    Ok(DocxSlice {
        para_start,
        para_end: actual_end,
        total_paragraphs: total,
        paragraphs: selected,
        content,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn build_minimal_docx(doc_xml: &str) -> Vec<u8> {
        let ct = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/xml"/>
</Types>"#;
        build_stored_zip(&[
            ("[Content_Types].xml", ct),
            ("word/document.xml", doc_xml.as_bytes()),
        ])
    }

    #[test]
    fn docx_decodes_numeric_character_references() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:r><w:t>Hello&#160;World&#x2019;s&#10;Next&amp;End</w:t></w:r>
    </w:p>
  </w:body>
</w:document>"#;
        let bytes = build_minimal_docx(xml);
        let slice = extract_paragraph_range(&bytes, 1, 1, None).unwrap();
        assert_eq!(slice.total_paragraphs, 1);
        assert_eq!(
            slice.paragraphs[0].text,
            "Hello\u{00A0}World\u{2019}s\nNext&End"
        );
    }

    fn make_doc(body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>{body}</w:body>
</w:document>"#
        )
    }

    #[test]
    fn docx_heading_styles_tabs_breaks_and_deleted_text_filtering() {
        let body = r#"
<w:p><w:pPr><w:pStyle w:val="Title"></w:pStyle></w:pPr><w:r><w:t>Main</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Subtitle"/></w:pPr><w:r><w:t>Sub</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>H2</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading7"/></w:pPr><w:r><w:t>H7</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle/></w:pPr><w:r><w:t>NoVal</w:t><w:tab/><w:t>AfterTab</w:t></w:r></w:p>
<w:p><w:r><w:t>Line1</w:t><w:br/><w:t>Line2</w:t><w:cr/><w:t>Line3</w:t></w:r></w:p>
<w:p><w:r><w:t>Keep</w:t><w:del><w:r><w:t>Gone</w:t><w:tab/><w:br/></w:r></w:del></w:r></w:p>
<w:p><w:tab/><w:br/><w:t>OutsideRun</w:t></w:p>
<w:p></w:p>"#;
        let bytes = build_minimal_docx(&make_doc(body));
        let preview = parse_preview(&bytes, 10, None).unwrap();
        assert_eq!(preview.total_paragraphs, 8);
        let levels: Vec<Option<u8>> = preview
            .sample_paragraphs
            .iter()
            .map(|p| p.heading_level)
            .collect();
        assert_eq!(levels[0], Some(1));
        assert_eq!(levels[1], Some(2));
        assert_eq!(levels[2], Some(2));
        assert_eq!(levels[3], None);
        assert_eq!(preview.sample_paragraphs[4].text, "NoVal\tAfterTab");
        assert_eq!(preview.sample_paragraphs[5].text, "Line1\nLine2\nLine3");
        assert_eq!(preview.sample_paragraphs[6].text, "Keep");
        assert!(!preview.sample_paragraphs[6].text.contains("Gone"));
        assert_eq!(preview.sample_paragraphs[7].text, "OutsideRun");
        assert_eq!(preview.headings.len(), 3);
        assert_eq!(preview.table_count, 0);
    }

    #[test]
    fn docx_missing_entries_bad_rels_and_malformed_xml_errors() {
        let ct = br#"<Types/>"#;
        let doc = make_doc("<w:p><w:t>x</w:t></w:p>").into_bytes();

        let no_doc = build_stored_zip(&[("[Content_Types].xml", ct)]);
        assert!(parse_preview(&no_doc, 10, None)
            .unwrap_err()
            .message
            .contains("缺少 word/document.xml"));

        let no_ct = build_stored_zip(&[("word/document.xml", doc.as_slice())]);
        let preview = parse_preview(&no_ct, 10, None).unwrap();
        assert_eq!(preview.total_paragraphs, 1);

        let bad_rels = build_stored_zip(&[
            ("[Content_Types].xml", ct),
            ("word/_rels/document.xml.rels", b"<Relationships></Other>"),
            ("word/document.xml", doc.as_slice()),
        ]);
        assert!(parse_preview(&bad_rels, 10, None).is_err());

        let bad_doc = build_minimal_docx("<w:document><w:body></Other>");
        assert!(parse_preview(&bad_doc, 10, None)
            .unwrap_err()
            .message
            .contains("document.xml 解析失败"));
    }

    #[test]
    fn docx_limits_and_cancellation_trigger_clean_errors() {
        let tables = format!("<w:tbl></w:tbl>{}", "<w:tbl></w:tbl>".repeat(MAX_DOCX_TABLES));
        let table_bytes = build_minimal_docx(&make_doc(&tables));
        assert!(parse_preview(&table_bytes, 10, None)
            .unwrap_err()
            .message
            .contains("表格数量超过安全上限"));

        let cells_body = format!(
            "<w:tbl>{}</w:tbl>",
            "<w:tc></w:tc>".repeat(MAX_DOCX_TABLE_CELLS + 1)
        );
        let cell_bytes = build_minimal_docx(&make_doc(&cells_body));
        assert!(parse_preview(&cell_bytes, 10, None)
            .unwrap_err()
            .message
            .contains("表格单元格数量超过安全上限"));

        let paragraphs_body = "<w:p><w:t>x</w:t></w:p>".repeat(MAX_DOCX_PARAGRAPHS + 1);
        let paragraph_bytes = build_minimal_docx(&make_doc(&paragraphs_body));
        assert!(parse_preview(&paragraph_bytes, 10, None)
            .unwrap_err()
            .message
            .contains("段落数量超过安全上限"));

        let cancel_body = "<w:p><w:r><w:t>x</w:t></w:r></w:p>".repeat(700);
        let cancel_bytes = build_minimal_docx(&make_doc(&cancel_body));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = parse_preview(&cancel_bytes, 10, Some(&cancel)).unwrap_err();
        assert!(err.message.contains("DOCX 解析已取消"));
    }

    #[test]
    fn docx_extract_range_validation_empty_docs_and_clamping() {
        let bytes = build_minimal_docx(&make_doc(
            "<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>One</w:t></w:r></w:p>\
             <w:p><w:r><w:t>Two</w:t></w:r></w:p>",
        ));
        assert!(extract_paragraph_range(&bytes, 0, 1, None).is_err());
        assert!(extract_paragraph_range(&bytes, 2, 1, None).is_err());
        assert!(extract_paragraph_range(&bytes, 3, 5, None)
            .unwrap_err()
            .message
            .contains("超出总段落数"));

        let slice = extract_paragraph_range(&bytes, 1, 99, None).unwrap();
        assert_eq!(slice.para_start, 1);
        assert_eq!(slice.para_end, 2);
        assert_eq!(slice.total_paragraphs, 2);
        assert_eq!(slice.content, "# One\n\nTwo");

        let empty = build_minimal_docx(&make_doc("<w:p></w:p>"));
        assert!(extract_paragraph_range(&empty, 1, 1, None)
            .unwrap_err()
            .message
            .contains("未包含可提取正文段落"));
    }
}
