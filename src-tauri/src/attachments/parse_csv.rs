//! RFC 4180 CSV/TSV parser (offline, read-only, zero formula execution).
//!
//! Preserves formula-like strings (`=`, `+`, `-`, `@`) as literal text and warns
//! explicitly instead of ever evaluating them.

use crate::attachments::limits::{MAX_CSV_CELLS, MAX_CSV_COLS, MAX_CSV_ROWS};
use crate::attachments::parse_text::decode_text_bytes;
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvPreview {
    pub delimiter: String,
    pub encoding: String,
    pub total_rows: usize,
    pub total_cols: usize,
    pub headers: Vec<String>,
    pub sample_rows: Vec<Vec<String>>,
    pub formula_literal_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvSlice {
    pub row_start: usize,
    pub row_end: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub total_rows: usize,
    pub total_cols: usize,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub markdown_table: String,
    pub formula_literal_count: usize,
    pub warnings: Vec<String>,
}

fn detect_delimiter(filename: &str, text: &str) -> char {
    if filename.to_ascii_lowercase().ends_with(".tsv") {
        return '\t';
    }
    let first_line = text.lines().next().unwrap_or("");
    let comma = first_line.matches(',').count();
    let tab = first_line.matches('\t').count();
    let semi = first_line.matches(';').count();
    if tab > comma && tab >= semi {
        '\t'
    } else if semi > comma && semi > tab {
        ';'
    } else {
        ','
    }
}

fn is_formula_like(cell: &str) -> bool {
    let trimmed = cell.trim_start();
    trimmed.starts_with('=')
        || (trimmed.starts_with('+') && trimmed.len() > 1 && !trimmed[1..].trim_start().starts_with(|c: char| c.is_ascii_digit()))
        || (trimmed.starts_with('-') && trimmed.len() > 1 && !trimmed[1..].trim_start().starts_with(|c: char| c.is_ascii_digit()))
        || trimmed.starts_with('@')
}

/// Parses RFC 4180 records supporting quoted fields, escaped quotes (`""`), and embedded newlines.
pub fn parse_records(
    text: &str,
    delimiter: char,
    cancel: Option<&CancellationToken>,
) -> AppResult<(Vec<Vec<String>>, usize)> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut total_cells = 0usize;
    let mut formula_count = 0usize;
    let mut chars = text.chars().peekable();

    let push_field = |row: &mut Vec<String>,
                      buf: &mut String,
                      total_cells: &mut usize,
                      formula_count: &mut usize|
     -> AppResult<()> {
        *total_cells += 1;
        if *total_cells > MAX_CSV_CELLS {
            return Err(AppError::invalid(format!(
                "CSV 单元格数量超过安全上限（最大 {MAX_CSV_CELLS}）"
            )));
        }
        if is_formula_like(buf) {
            *formula_count += 1;
        }
        row.push(std::mem::take(buf));
        if row.len() > MAX_CSV_COLS {
            return Err(AppError::invalid(format!(
                "CSV 列数超过安全上限（最大 {MAX_CSV_COLS}）"
            )));
        }
        Ok(())
    };

    while let Some(ch) = chars.next() {
        if let Some(tok) = cancel {
            if total_cells & 0x0FFF == 0 && tok.is_cancelled() {
                return Err(AppError::invalid("CSV 解析已取消"));
            }
        }
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delimiter {
            push_field(&mut current_row, &mut field, &mut total_cells, &mut formula_count)?;
        } else if ch == '\n' {
            push_field(&mut current_row, &mut field, &mut total_cells, &mut formula_count)?;
            rows.push(std::mem::take(&mut current_row));
            if rows.len() > MAX_CSV_ROWS {
                return Err(AppError::invalid(format!(
                    "CSV 行数超过安全上限（最大 {MAX_CSV_ROWS}）"
                )));
            }
        } else {
            field.push(ch);
        }
    }

    if in_quotes {
        return Err(AppError::invalid("CSV 引号未闭合，文件可能已截断或损坏"));
    }
    if !field.is_empty() || !current_row.is_empty() {
        push_field(&mut current_row, &mut field, &mut total_cells, &mut formula_count)?;
        rows.push(current_row);
        if rows.len() > MAX_CSV_ROWS {
            return Err(AppError::invalid(format!(
                "CSV 行数超过安全上限（最大 {MAX_CSV_ROWS}）"
            )));
        }
    }
    Ok((rows, formula_count))
}

pub fn parse_preview(
    bytes: &[u8],
    filename: &str,
    sample_rows_limit: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<CsvPreview> {
    let decoded = decode_text_bytes(bytes)?;
    let delimiter = detect_delimiter(filename, &decoded.text);
    let (rows, formula_count) = parse_records(&decoded.text, delimiter, cancel)?;
    let mut warnings = decoded.warnings;
    if formula_count > 0 {
        warnings.push(format!(
            "检测到 {formula_count} 个以公式符号开头的单元格，已严格按纯文本字面量保留，不执行公式"
        ));
    }
    let total_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let headers = rows.first().cloned().unwrap_or_default();
    let sample_rows = rows
        .iter()
        .skip(1)
        .take(sample_rows_limit.max(1))
        .cloned()
        .collect();
    let delim_label = match delimiter {
        '\t' => "tab",
        ';' => "semicolon",
        _ => "comma",
    };
    Ok(CsvPreview {
        delimiter: delim_label.to_owned(),
        encoding: decoded.encoding,
        total_rows: rows.len(),
        total_cols,
        headers,
        sample_rows,
        formula_literal_count: formula_count,
        warnings,
    })
}

/// Formats rows into a safe Markdown table (escaping pipes and newlines).
pub fn format_markdown_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let esc = |s: &str| {
        s.replace('|', "\\|")
            .replace('\n', " ")
            .replace('\r', "")
    };
    let cols = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return String::new();
    }
    let mut out = String::new();
    out.push('|');
    for c in 0..cols {
        let cell = headers.get(c).map(String::as_str).unwrap_or("");
        out.push(' ');
        out.push_str(&esc(cell));
        out.push_str(" |");
    }
    out.push('\n');
    out.push('|');
    for _ in 0..cols {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in rows {
        out.push('|');
        for c in 0..cols {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            out.push(' ');
            out.push_str(&esc(cell));
            out.push_str(" |");
        }
        out.push('\n');
    }
    out
}

/// Extracts an explicit 1-based inclusive row/column range from CSV bytes.
/// Row 1 is the header row; selecting e.g. `row_start=2, row_end=5` keeps header context
/// labeled separately while returning rows 2..=5.
pub fn extract_slice(
    bytes: &[u8],
    filename: &str,
    row_start: usize,
    row_end: usize,
    col_start: usize,
    col_end: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<CsvSlice> {
    if row_start == 0 || row_end < row_start || col_start == 0 || col_end < col_start {
        return Err(AppError::invalid(format!(
            "CSV 范围无效：行 {row_start}-{row_end}，列 {col_start}-{col_end}（从 1 开始）"
        )));
    }
    let decoded = decode_text_bytes(bytes)?;
    let delimiter = detect_delimiter(filename, &decoded.text);
    let (all_rows, formula_count) = parse_records(&decoded.text, delimiter, cancel)?;
    let total_rows = all_rows.len();
    let total_cols = all_rows.iter().map(Vec::len).max().unwrap_or(0);
    if total_rows == 0 || total_cols == 0 {
        return Err(AppError::invalid("CSV 文件没有可读数据"));
    }
    if row_start > total_rows || col_start > total_cols {
        return Err(AppError::invalid(format!(
            "所选范围超出表格边界（总 {total_rows} 行 × {total_cols} 列）"
        )));
    }
    let actual_row_end = row_end.min(total_rows);
    let actual_col_end = col_end.min(total_cols);

    let slice_row = |row: &[String]| -> Vec<String> {
        (col_start - 1..actual_col_end)
            .map(|c| row.get(c).cloned().unwrap_or_default())
            .collect()
    };

    let headers = slice_row(&all_rows[0]);
    let data_start_idx = if row_start == 1 { 1 } else { row_start - 1 };
    let selected_rows: Vec<Vec<String>> = all_rows
        .iter()
        .skip(data_start_idx.min(total_rows))
        .take(actual_row_end.saturating_sub(data_start_idx))
        .map(|r| slice_row(r))
        .collect();

    let markdown_table = format_markdown_table(&headers, &selected_rows);
    let mut warnings = decoded.warnings;
    if formula_count > 0 {
        warnings.push(format!(
            "表格含 {formula_count} 个公式样前缀单元格，已按纯文本字面量保留，未执行"
        ));
    }

    Ok(CsvSlice {
        row_start,
        row_end: actual_row_end,
        col_start,
        col_end: actual_col_end,
        total_rows,
        total_cols,
        headers,
        rows: selected_rows,
        markdown_table,
        formula_literal_count: formula_count,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::limits::{MAX_CSV_COLS, MAX_CSV_ROWS};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn delimiters_markdown_and_empty_or_out_of_range_slices() {
        let tsv = parse_preview(b"a\tb\n1\t2", "data.tsv", 5, None).unwrap();
        assert_eq!(tsv.delimiter, "tab");
        assert_eq!(tsv.total_cols, 2);

        let tabbed = parse_preview(b"a\tb\tc,d\n1\t2\t3,4", "q.csv", 5, None).unwrap();
        assert_eq!(tabbed.delimiter, "tab");

        let semi = parse_preview(b"a;b;c,d\n1;2;3,4", "q.csv", 5, None).unwrap();
        assert_eq!(semi.delimiter, "semicolon");

        let tied = parse_preview(b"a\tb;c", "q.csv", 5, None).unwrap();
        assert_eq!(tied.delimiter, "tab");

        assert_eq!(format_markdown_table(&[], &[]), "");

        let err = extract_slice(b"", "empty.csv", 1, 1, 1, 1, None).unwrap_err();
        assert!(err.message.contains("没有可读数据"));

        let err = extract_slice(b"a,b\n1,2\n", "a.csv", 0, 1, 1, 1, None).unwrap_err();
        assert!(err.message.contains("范围无效"));
        assert!(extract_slice(b"a,b\n1,2\n", "a.csv", 1, 1, 0, 1, None).is_err());
        assert!(extract_slice(b"a,b\n1,2\n", "a.csv", 2, 1, 1, 1, None).is_err());

        let row_oob = extract_slice(b"a,b\n1,2\n", "a.csv", 5, 5, 1, 1, None).unwrap_err();
        assert!(row_oob.message.contains("超出表格边界"));
        let col_oob = extract_slice(b"a,b\n1,2\n", "a.csv", 1, 1, 3, 5, None).unwrap_err();
        assert!(col_oob.message.contains("超出表格边界"));

        // Final record without trailing newline is emitted and clamps to bounds.
        let slice = extract_slice(b"a,b\n1,2", "a.csv", 2, 9, 1, 9, None).unwrap();
        assert_eq!(slice.row_start, 2);
        assert_eq!(slice.row_end, 2);
        assert_eq!(slice.col_end, 2);
        assert_eq!(slice.rows, vec![vec!["1".to_owned(), "2".to_owned()]]);
        assert!(slice.markdown_table.contains("| 1 | 2 |"));
    }

    #[test]
    fn parse_records_enforces_caps_cancellation_and_quote_errors() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = parse_preview(b"a,b\n", "q.csv", 10, Some(&cancel)).unwrap_err();
        assert!(err.message.contains("CSV 解析已取消"));

        let too_many_cols = vec!["a"; MAX_CSV_COLS + 1].join(",");
        let err = parse_records(&too_many_cols, ',', None).unwrap_err();
        assert!(err.message.contains("列数超过安全上限"));

        let row_line = format!("{}\n", vec!["a"; MAX_CSV_COLS].join(","));
        let huge_cells = row_line.repeat(1_000);
        let err = parse_records(&huge_cells, ',', None).unwrap_err();
        assert!(err.message.contains("单元格数量超过安全上限"));

        let too_many_rows = "\n".repeat(MAX_CSV_ROWS + 1);
        let err = parse_records(&too_many_rows, ',', None).unwrap_err();
        assert!(err.message.contains("行数超过安全上限"));

        let mut trailing_overflow = "\n".repeat(MAX_CSV_ROWS);
        trailing_overflow.push_str("tail");
        let err = parse_records(&trailing_overflow, ',', None).unwrap_err();
        assert!(err.message.contains("行数超过安全上限"));

        assert!(parse_records("a,\"unterminated", ',', None).is_err());
    }
}
