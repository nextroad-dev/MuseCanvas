//! Hard caps, safety limits, and path validation rules for local attachments.
//!
//! Every parser and storage helper checks these limits proactively so hostile
//! inputs (zip bombs, decompression streams, giant images, deep XML, traversal
//! paths, symlinks) fail cleanly instead of exhausting memory, disk, or CPU.

use crate::contract::{AppError, AppResult};
use std::path::{Component, Path};
use std::time::Duration;

/// Maximum files accepted in a single select/drop/paste batch.
pub const MAX_BATCH_ITEMS: usize = 10;
/// Maximum raw size of a single imported file (25 MiB).
pub const MAX_ITEM_BYTES: u64 = 25 * 1024 * 1024;
/// Maximum combined raw size of one import batch (60 MiB).
pub const MAX_BATCH_BYTES: u64 = 60 * 1024 * 1024;

/// Image dimension and pixel caps (defense against decompression bombs).
pub const MAX_IMAGE_DIMENSION: u32 = 8_192;
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;
/// Maximum raw image bytes allowed when encoding into a multimodal model request.
pub const MAX_IMAGE_SEND_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_IMAGE_SEND_TOTAL_BYTES: usize = 20 * 1024 * 1024;

/// Plain text / Markdown caps.
pub const MAX_TEXT_LINES: usize = 200_000;
pub const MAX_TEXT_BYTES: usize = 25 * 1024 * 1024;

/// CSV caps.
pub const MAX_CSV_ROWS: usize = 100_000;
pub const MAX_CSV_COLS: usize = 512;
pub const MAX_CSV_CELLS: usize = 500_000;

/// OOXML ZIP archive caps (XLSX / DOCX).
pub const MAX_ZIP_ENTRIES: usize = 1_024;
pub const MAX_ZIP_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_ZIP_TOTAL_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
/// Compression ratio check only activates once expanded bytes cross this floor,
/// avoiding false positives on tiny legitimate XML files.
pub const ZIP_RATIO_CHECK_FLOOR_BYTES: u64 = 64 * 1024;
pub const MAX_ZIP_COMPRESSION_RATIO: u64 = 100;

/// XML structural caps.
pub const MAX_XML_DEPTH: usize = 64;
pub const MAX_XML_EVENTS: usize = 500_000;

/// XLSX caps.
pub const MAX_XLSX_SHEETS: usize = 64;
pub const MAX_XLSX_ROWS_PER_SHEET: usize = 50_000;
pub const MAX_XLSX_COLS_PER_SHEET: usize = 256;
pub const MAX_XLSX_TOTAL_CELLS: usize = 250_000;

/// DOCX caps.
pub const MAX_DOCX_PARAGRAPHS: usize = 50_000;
pub const MAX_DOCX_TABLES: usize = 500;
pub const MAX_DOCX_TABLE_CELLS: usize = 100_000;

/// PDF caps.
pub const MAX_PDF_PAGES: usize = 500;
pub const MAX_PDF_OBJECTS: usize = 200_000;
pub const MAX_PDF_STREAM_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_PDF_TOTAL_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_PDF_COMPRESSION_RATIO: u64 = 100;

/// Background parse timeout per attachment.
pub const PARSE_TIMEOUT: Duration = Duration::from_secs(15);

/// Conservative default outbound character budget for attachment text slices.
/// Never silently truncated: exceeding this rejects send until the user narrows range.
pub const DEFAULT_SEND_CHAR_BUDGET: usize = 24_000;

/// Maximum preview snippet chars captured for immutable source citations.
pub const MAX_CITATION_SNIPPET_CHARS: usize = 600;

/// Checks batch item count and combined byte size before importing.
pub fn validate_batch(item_sizes: &[u64]) -> AppResult<()> {
    if item_sizes.is_empty() {
        return Err(AppError::invalid("未选择任何附件"));
    }
    if item_sizes.len() > MAX_BATCH_ITEMS {
        return Err(AppError::invalid(format!(
            "单次最多导入 {MAX_BATCH_ITEMS} 个附件（当前 {} 个）",
            item_sizes.len()
        )));
    }
    let mut total: u64 = 0;
    for (idx, &size) in item_sizes.iter().enumerate() {
        if size == 0 {
            return Err(AppError::invalid(format!(
                "第 {} 个附件为空文件，已拒绝导入",
                idx + 1
            )));
        }
        if size > MAX_ITEM_BYTES {
            return Err(AppError::invalid(format!(
                "第 {} 个附件超过单文件上限（最大 {} MiB，当前 {:.1} MiB）",
                idx + 1,
                MAX_ITEM_BYTES / (1024 * 1024),
                size as f64 / (1024.0 * 1024.0)
            )));
        }
        total = total
            .checked_add(size)
            .ok_or_else(|| AppError::invalid("附件总大小溢出"))?;
    }
    if total > MAX_BATCH_BYTES {
        return Err(AppError::invalid(format!(
            "单次附件总大小超过上限（最大 {} MiB，当前 {:.1} MiB）",
            MAX_BATCH_BYTES / (1024 * 1024),
            total as f64 / (1024.0 * 1024.0)
        )));
    }
    Ok(())
}

/// Validates a relative path from an archive or database record against traversal,
/// absolute paths, Windows drive prefixes, UNC prefixes, backslashes, and NUL bytes.
pub fn validate_archive_relative_path(raw: &str) -> AppResult<String> {
    if raw.is_empty() {
        return Err(AppError::invalid("归档路径为空"));
    }
    if raw.contains('\0') {
        return Err(AppError::invalid("归档路径包含非法空字符"));
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.starts_with("//") {
        return Err(AppError::invalid(format!("拒绝绝对路径或 UNC 路径：{raw}")));
    }
    if raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':' {
        return Err(AppError::invalid(format!("拒绝包含盘符的归档路径：{raw}")));
    }
    let normalized = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(AppError::invalid(format!("拒绝目录遍历路径：{raw}")));
        }
        if seg.contains(':') {
            return Err(AppError::invalid(format!("拒绝包含冒号的归档路径：{raw}")));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err(AppError::invalid(format!("归档路径无效：{raw}")));
    }
    Ok(parts.join("/"))
}

/// Validates that a stored relative path stays strictly under `base_dir`,
/// containing only `Component::Normal` segments (never `..`, root, or prefix).
pub fn resolve_contained_path(base_dir: &Path, relative_path: &str) -> AppResult<std::path::PathBuf> {
    let clean = validate_archive_relative_path(relative_path)?;
    let mut out = base_dir.to_path_buf();
    for comp in Path::new(&clean).components() {
        match comp {
            Component::Normal(segment) => out.push(segment),
            _ => {
                return Err(AppError::invalid(format!(
                    "存储相对路径不安全：{relative_path}"
                )));
            }
        }
    }
    Ok(out)
}

/// Validates a user-provided display filename (strips directory components safely,
/// rejects control chars, caps UTF-8 length without splitting code points).
pub fn sanitize_display_filename(raw: &str) -> String {
    let stripped = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment")
        .trim();
    let cleaned: String = stripped
        .chars()
        .filter(|c| !c.is_control() && *c != '\0')
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "attachment".to_owned();
    }
    let max_chars = 180;
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

/// Lowercase hex encoding helper (avoids extra crate dependency).
pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Checks if a decompression step violates byte or ratio caps.
pub fn check_expansion_budget(
    compressed_bytes: u64,
    entry_expanded: u64,
    total_expanded: u64,
    max_entry: u64,
    max_total: u64,
    max_ratio: u64,
    label: &str,
) -> AppResult<()> {
    if entry_expanded > max_entry {
        return Err(AppError::invalid(format!(
            "{label} 解压体积超过单条目上限（最大 {} MiB）",
            max_entry / (1024 * 1024)
        )));
    }
    if total_expanded > max_total {
        return Err(AppError::invalid(format!(
            "{label} 解压总体积超过安全上限（最大 {} MiB）",
            max_total / (1024 * 1024)
        )));
    }
    if entry_expanded >= ZIP_RATIO_CHECK_FLOOR_BYTES {
        let denom = compressed_bytes.max(1);
        if entry_expanded / denom > max_ratio {
            return Err(AppError::invalid(format!(
                "{label} 压缩比异常（超过 {max_ratio}:1），已拒绝疑似压缩炸弹"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_validation_handles_empty_segments_dot_and_colon_segments() {
        assert_eq!(
            validate_archive_relative_path("./xl//worksheets/./sheet1.xml").unwrap(),
            "xl/worksheets/sheet1.xml"
        );
        assert_eq!(
            validate_archive_relative_path("xl\\worksheets\\sheet1.xml").unwrap(),
            "xl/worksheets/sheet1.xml"
        );
        for bad in ["xl/a:b.xml", ".", "./.", "..", "a/../b", "xl/./..", ":"] {
            assert!(validate_archive_relative_path(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn sanitize_display_filename_handles_dots_controls_and_long_names() {
        assert_eq!(sanitize_display_filename(".."), "attachment");
        assert_eq!(sanitize_display_filename("..."), "attachment");
        assert_eq!(sanitize_display_filename("dir/"), "attachment");
        assert_eq!(sanitize_display_filename("   "), "attachment");
        assert_eq!(sanitize_display_filename("dir\\a\x01b.txt"), "ab.txt");
        assert_eq!(sanitize_display_filename(" ...hidden... "), "hidden");
        let long = "a".repeat(220);
        let cleaned = sanitize_display_filename(&long);
        assert_eq!(cleaned.chars().count(), 180);
    }

    #[test]
    fn expansion_budget_reports_entry_total_and_ratio_violations() {
        assert!(
            check_expansion_budget(1, 10, 10, 100, 1_000, 100, "plain").is_ok()
        );
        let entry = check_expansion_budget(1, 101, 101, 100, 1_000, 100, "entry")
            .unwrap_err();
        assert!(entry.message.contains("单条目上限"));

        let total = check_expansion_budget(1, 10, 1_001, 100, 1_000, 100, "total")
            .unwrap_err();
        assert!(total.message.contains("总体积"));

        // Ratio check activates once expanded bytes reach the floor.
        let ratio = check_expansion_budget(
            1,
            ZIP_RATIO_CHECK_FLOOR_BYTES,
            ZIP_RATIO_CHECK_FLOOR_BYTES,
            10_000_000,
            10_000_000,
            100,
            "ratio",
        )
        .unwrap_err();
        assert!(ratio.message.contains("压缩比异常"));

        assert!(check_expansion_budget(
            ZIP_RATIO_CHECK_FLOOR_BYTES,
            ZIP_RATIO_CHECK_FLOOR_BYTES,
            ZIP_RATIO_CHECK_FLOOR_BYTES,
            10_000_000,
            10_000_000,
            100,
            "ratio-ok",
        )
        .is_ok());
    }
}
