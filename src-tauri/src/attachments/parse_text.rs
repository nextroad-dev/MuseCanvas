//! Offline TXT and Markdown parser with BOM/encoding handling, outline extraction,
//! and explicit 1-based line-range slicing.

use crate::attachments::limits::{MAX_TEXT_BYTES, MAX_TEXT_LINES};
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedText {
    pub text: String,
    pub encoding: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkdownHeading {
    pub line: usize,
    pub level: u8,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPreview {
    pub encoding: String,
    pub total_lines: usize,
    pub total_chars: usize,
    pub headings: Vec<MarkdownHeading>,
    pub sample_lines: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSlice {
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
    pub content: String,
    pub char_count: usize,
}

/// Decodes raw text bytes safely (UTF-8 / BOM / UTF-16LE / UTF-16BE / GB18030 fallback).
pub fn decode_text_bytes(bytes: &[u8]) -> AppResult<DecodedText> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(AppError::invalid(format!(
            "文本文件超过大小上限（最大 {} MiB）",
            MAX_TEXT_BYTES / (1024 * 1024)
        )));
    }
    let mut warnings = Vec::new();
    let (decoded, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        match std::str::from_utf8(rest) {
            Ok(s) => (s.to_owned(), "UTF-8-BOM"),
            Err(_) => {
                let (cow, _, had_err) = encoding_rs::UTF_8.decode(rest);
                if had_err {
                    warnings.push("文本包含无法严格按 UTF-8 解码的字节，已用替换字符保留".to_owned());
                }
                (cow.into_owned(), "UTF-8-BOM")
            }
        }
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, had_err) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        if had_err {
            warnings.push("UTF-16LE 解码出现异常序列，已用替换字符保留".to_owned());
        }
        (cow.into_owned(), "UTF-16LE")
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, had_err) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        if had_err {
            warnings.push("UTF-16BE 解码出现异常序列，已用替换字符保留".to_owned());
        }
        (cow.into_owned(), "UTF-16BE")
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        (s.to_owned(), "UTF-8")
    } else {
        // Common legacy Chinese Windows encoding fallback (offline, deterministic).
        let (cow, _, had_err) = encoding_rs::GB18030.decode(bytes);
        if had_err {
            warnings.push("未识别为 UTF-8，按 GB18030 解码时出现替换字符".to_owned());
        } else {
            warnings.push("未检测到 UTF-8，已按 GB18030 离线解码，请核对中文字符".to_owned());
        }
        (cow.into_owned(), "GB18030")
    };

    if decoded.contains('\0') {
        return Err(AppError::invalid("文本包含非法空字符，已拒绝解析"));
    }
    let normalized = decoded.replace("\r\n", "\n").replace('\r', "\n");
    Ok(DecodedText {
        text: normalized,
        encoding: encoding.to_owned(),
        warnings,
    })
}

pub fn split_lines_checked(text: &str) -> AppResult<Vec<&str>> {
    let lines: Vec<&str> = if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    };
    if lines.len() > MAX_TEXT_LINES {
        return Err(AppError::invalid(format!(
            "文本行数超过安全上限（最大 {MAX_TEXT_LINES} 行，当前 {} 行）",
            lines.len()
        )));
    }
    Ok(lines)
}

pub fn parse_preview(bytes: &[u8], is_markdown: bool, sample_limit: usize) -> AppResult<TextPreview> {
    let decoded = decode_text_bytes(bytes)?;
    let lines = split_lines_checked(&decoded.text)?;
    let mut headings = Vec::new();
    if is_markdown {
        let mut in_fence = false;
        for (idx, line) in lines.iter().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) {
                let rest = &trimmed[hashes..];
                if rest.starts_with(' ') || rest.starts_with('\t') {
                    headings.push(MarkdownHeading {
                        line: idx + 1,
                        level: hashes as u8,
                        title: rest.trim().to_owned(),
                    });
                }
            }
        }
    }
    let sample_lines = lines
        .iter()
        .take(sample_limit.max(1))
        .map(|s| (*s).to_owned())
        .collect();
    Ok(TextPreview {
        encoding: decoded.encoding,
        total_lines: lines.len(),
        total_chars: decoded.text.chars().count(),
        headings,
        sample_lines,
        warnings: decoded.warnings,
    })
}

/// Extracts an explicit 1-based inclusive line range. Never silently truncates.
pub fn extract_line_range(bytes: &[u8], start_line: usize, end_line: usize) -> AppResult<TextSlice> {
    if start_line == 0 || end_line < start_line {
        return Err(AppError::invalid(format!(
            "行号范围无效：{start_line}-{end_line}（起始行从 1 开始且结束行不能小于起始行）"
        )));
    }
    let decoded = decode_text_bytes(bytes)?;
    let lines = split_lines_checked(&decoded.text)?;
    let total_lines = lines.len();
    if total_lines == 0 {
        return Err(AppError::invalid("文本文件没有可读行"));
    }
    if start_line > total_lines {
        return Err(AppError::invalid(format!(
            "起始行 {start_line} 超出总行数 {total_lines}"
        )));
    }
    let clamped_end = end_line.min(total_lines);
    let content = lines[start_line - 1..clamped_end].join("\n");
    let char_count = content.chars().count();
    Ok(TextSlice {
        start_line,
        end_line: clamped_end,
        total_lines,
        content,
        char_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_text_covers_limits_boms_utf16_gb_fallback_and_nul_rejection() {
        let oversize = vec![b'a'; MAX_TEXT_BYTES + 1];
        let err = decode_text_bytes(&oversize).unwrap_err();
        assert!(err.message.contains("大小上限"));

        // UTF-8 BOM with invalid UTF-8 tail emits replacement warning.
        // Avoid a UTF-16 BOM-like tail because encoding_rs::Encoding::decode sniffs BOMs.
        let bad_bom = [0xEF, 0xBB, 0xBF, 0xE4, 0xB8];
        let decoded = decode_text_bytes(&bad_bom).unwrap();
        assert_eq!(decoded.encoding, "UTF-8-BOM");
        assert!(decoded.warnings.iter().any(|w| w.contains("替换字符")));

        // UTF-16LE / UTF-16BE valid and malformed odd-length inputs.
        let mut le = vec![0xFF, 0xFE];
        for unit in "Hi".encode_utf16() {
            le.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode_text_bytes(&le).unwrap();
        assert_eq!(decoded.encoding, "UTF-16LE");
        assert_eq!(decoded.text, "Hi");
        assert!(decoded.warnings.is_empty());

        let bad_le = [0xFF, 0xFE, 0x41];
        let decoded = decode_text_bytes(&bad_le).unwrap();
        assert_eq!(decoded.encoding, "UTF-16LE");
        assert!(decoded.warnings.iter().any(|w| w.contains("UTF-16LE")));

        let be = [0xFE, 0xFF, 0x00, 0x48, 0x00, 0x69];
        let decoded = decode_text_bytes(&be).unwrap();
        assert_eq!(decoded.encoding, "UTF-16BE");
        assert_eq!(decoded.text, "Hi");

        let bad_be = [0xFE, 0xFF, 0x48];
        let decoded = decode_text_bytes(&bad_be).unwrap();
        assert_eq!(decoded.encoding, "UTF-16BE");
        assert!(decoded.warnings.iter().any(|w| w.contains("UTF-16BE")));

        // Invalid GB18030 fallback emits replacement warning.
        let decoded = decode_text_bytes(&[0xFF, 0xFF, 0xFF]).unwrap();
        assert_eq!(decoded.encoding, "GB18030");
        assert!(decoded.warnings.iter().any(|w| w.contains("替换字符")));

        assert!(decode_text_bytes(b"a\0b").is_err());
    }

    #[test]
    fn preview_headings_empty_text_line_limits_and_extraction_errors() {
        assert!(split_lines_checked("").unwrap().is_empty());

        let empty_preview = parse_preview(b"", false, 10).unwrap();
        assert_eq!(empty_preview.total_lines, 0);
        assert_eq!(empty_preview.total_chars, 0);

        let too_many_lines = "\n".repeat(MAX_TEXT_LINES);
        let err = parse_preview(too_many_lines.as_bytes(), false, 10).unwrap_err();
        assert!(err.message.contains("行数超过安全上限"));

        let err = extract_line_range(b"", 1, 1).unwrap_err();
        assert!(err.message.contains("没有可读行"));

        let err = extract_line_range(b"a\nb", 3, 4).unwrap_err();
        assert!(err.message.contains("超出总行数"));
        assert!(extract_line_range(b"a\nb", 0, 1).is_err());
        assert!(extract_line_range(b"a\nb", 2, 1).is_err());

        let clamped = extract_line_range(b"a\nb", 2, 99).unwrap();
        assert_eq!(clamped.start_line, 2);
        assert_eq!(clamped.end_line, 2);
        assert_eq!(clamped.content, "b");
        assert_eq!(clamped.char_count, 1);

        let markdown = "#NoSpace\n#\tTab\n####### seven\n~~~\n# fenced\n~~~\n# Space\n## \n";
        let preview = parse_preview(markdown.as_bytes(), true, 10).unwrap();
        let titles: Vec<&str> = preview.headings.iter().map(|h| h.title.as_str()).collect();
        assert_eq!(titles, vec!["Tab", "Space", ""]);
        assert_eq!(preview.headings[0].level, 1);
        assert_eq!(preview.headings[1].level, 1);
        assert_eq!(preview.headings[2].level, 2);

        // Sampling still returns at least one line when a zero limit is requested.
        let sampled = parse_preview(b"one\ntwo", false, 0).unwrap();
        assert_eq!(sampled.sample_lines, vec!["one"]);
    }
}
