//! Read-only XLSX parser (offline, zero macro/external-link/formula execution).
//!
//! Uses `zip_safe` + `xml_safe` (`quick-xml`) with strict sheet, row, column, and
//! total cell caps. Formula elements (`<f>`) are NEVER evaluated; only cached `<v>`
//! values are displayed alongside an explicit `formulaNotExecuted` warning.

use crate::attachments::limits::{
    MAX_XLSX_COLS_PER_SHEET, MAX_XLSX_ROWS_PER_SHEET, MAX_XLSX_SHEETS, MAX_XLSX_TOTAL_CELLS,
};
use crate::attachments::parse_csv::format_markdown_table;
use crate::attachments::xml_safe::{
    attr_value, local_name, parse_and_validate_rels, resolve_ooxml_target, safe_reader,
    validate_content_types, XmlGuard,
};
use crate::attachments::zip_safe::SafeZipReader;
use crate::contract::{AppError, AppResult};
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XlsxSheetMeta {
    pub index: usize,
    pub name: String,
    pub row_count: usize,
    pub col_count: usize,
    pub has_formulas: bool,
    pub sample_rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XlsxPreview {
    pub sheets: Vec<XlsxSheetMeta>,
    pub total_cells: usize,
    pub formula_cell_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XlsxSlice {
    pub sheet_index: usize,
    pub sheet_name: String,
    pub row_start: usize,
    pub row_end: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub total_rows: usize,
    pub total_cols: usize,
    pub rows: Vec<Vec<String>>,
    pub markdown_table: String,
    pub formula_cell_count: usize,
    pub warnings: Vec<String>,
}

struct WorkbookSheetRef {
    name: String,
    zip_path: String,
}

fn validate_and_open_xlsx<'a>(
    bytes: &'a [u8],
    warnings: &mut Vec<String>,
) -> AppResult<(SafeZipReader<'a>, Vec<WorkbookSheetRef>, Vec<String>)> {
    let mut zip = SafeZipReader::open(bytes)?;

    // Validate Content_Types and all `.rels` entries in the package for security.
    if let Some(ct) = zip.read_entry_utf8_ci("[Content_Types].xml")? {
        validate_content_types(&ct, "[Content_Types].xml")?;
    }
    let rels_names: Vec<String> = zip
        .entries()
        .iter()
        .filter(|e| e.name.to_ascii_lowercase().ends_with(".rels"))
        .map(|e| e.name.clone())
        .collect();
    let mut wb_rels_map: HashMap<String, String> = HashMap::new();
    for rels_name in rels_names {
        if let Some(xml) = zip.read_entry_utf8_ci(&rels_name)? {
            let rels = parse_and_validate_rels(&xml, &rels_name, warnings)?;
            if rels_name.eq_ignore_ascii_case("xl/_rels/workbook.xml.rels") {
                for r in rels {
                    if !r.external {
                        let resolved = resolve_ooxml_target(&rels_name, &r.target)?;
                        wb_rels_map.insert(r.id, resolved);
                    }
                }
            }
        }
    }

    let wb_xml = zip
        .read_entry_utf8_ci("xl/workbook.xml")?
        .ok_or_else(|| AppError::invalid("XLSX 缺少 xl/workbook.xml"))?;
    let sheets = parse_workbook_sheets(&wb_xml, &wb_rels_map)?;
    if sheets.is_empty() {
        return Err(AppError::invalid("XLSX 未包含任何工作表"));
    }
    if sheets.len() > MAX_XLSX_SHEETS {
        return Err(AppError::invalid(format!(
            "XLSX 工作表数量超过安全上限（最大 {MAX_XLSX_SHEETS}，当前 {}）",
            sheets.len()
        )));
    }

    let shared_strings = match zip.read_entry_utf8_ci("xl/sharedStrings.xml")? {
        Some(ss_xml) => parse_shared_strings(&ss_xml)?,
        None => Vec::new(),
    };

    Ok((zip, sheets, shared_strings))
}

fn parse_workbook_sheets(
    xml: &str,
    rels_map: &HashMap<String, String>,
) -> AppResult<Vec<WorkbookSheetRef>> {
    let mut reader = safe_reader(xml, "xl/workbook.xml")?;
    let mut guard = XmlGuard::default();
    let mut buf = Vec::new();
    let mut sheets = Vec::new();

    loop {
        guard.tick("xl/workbook.xml")?;
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                guard.enter("xl/workbook.xml")?;
                if local_name(e.name().as_ref()) == "sheet" {
                    if let Some(s) = extract_sheet_ref(&e, rels_map)? {
                        sheets.push(s);
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "sheet" {
                    if let Some(s) = extract_sheet_ref(&e, rels_map)? {
                        sheets.push(s);
                    }
                }
            }
            Ok(Event::End(_)) => guard.leave(),
            Ok(Event::Eof) => break,
            Err(e) => return Err(AppError::invalid(format!("workbook.xml 解析失败：{e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(sheets)
}

fn extract_sheet_ref(
    e: &quick_xml::events::BytesStart<'_>,
    rels_map: &HashMap<String, String>,
) -> AppResult<Option<WorkbookSheetRef>> {
    let name = attr_value(e, "name")?.unwrap_or_else(|| "Sheet".to_owned());
    let rid = attr_value(e, "id")?.unwrap_or_default();
    let Some(zip_path) = rels_map.get(&rid).cloned() else {
        return Ok(None);
    };
    Ok(Some(WorkbookSheetRef { name, zip_path }))
}

fn parse_shared_strings(xml: &str) -> AppResult<Vec<String>> {
    let mut reader = safe_reader(xml, "xl/sharedStrings.xml")?;
    let mut guard = XmlGuard::default();
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut in_rph = false; // Ignore phonetic guide text (<rPh>).
    let mut current = String::new();

    loop {
        guard.tick("xl/sharedStrings.xml")?;
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                guard.enter("xl/sharedStrings.xml")?;
                match local_name(e.name().as_ref()) {
                    "si" => {
                        in_si = true;
                        current.clear();
                    }
                    "rPh" => in_rph = true,
                    "t" if in_si && !in_rph => in_t = true,
                    _ => {}
                }
            }
            Ok(Event::Text(e)) if in_si && in_t && !in_rph => {
                current.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_si && in_t && !in_rph => {
                current.push_str(&unescape_builtin_entity(e.as_ref())?);
            }
            Ok(Event::End(e)) => {
                guard.leave();
                match local_name(e.name().as_ref()) {
                    "si" => {
                        in_si = false;
                        out.push(std::mem::take(&mut current));
                        if out.len() > MAX_XLSX_TOTAL_CELLS {
                            return Err(AppError::invalid("XLSX 共享字符串表超过安全上限"));
                        }
                    }
                    "rPh" => in_rph = false,
                    "t" => in_t = false,
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(AppError::invalid(format!("sharedStrings.xml 解析失败：{e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

pub(crate) fn unescape_builtin_entity(name: &str) -> AppResult<Cow<'static, str>> {
    match name {
        "amp" => Ok(Cow::Borrowed("&")),
        "lt" => Ok(Cow::Borrowed("<")),
        "gt" => Ok(Cow::Borrowed(">")),
        "quot" => Ok(Cow::Borrowed("\"")),
        "apos" => Ok(Cow::Borrowed("'")),
        other if other.starts_with('#') => {
            let cp_res = if let Some(hex) = other
                .strip_prefix("#x")
                .or_else(|| other.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16)
            } else {
                other[1..].parse::<u32>()
            };
            let cp = cp_res.map_err(|_| {
                AppError::invalid(format!("拒绝无效的 XML 字符引用（&{other};）"))
            })?;
            if cp == 0 {
                return Err(AppError::invalid("拒绝包含空字符（&#0;）的 XML 字符引用"));
            }
            let ch = char::from_u32(cp).ok_or_else(|| {
                AppError::invalid(format!("拒绝越界或非法的 XML Unicode 码点（&{other};）"))
            })?;
            Ok(Cow::Owned(ch.to_string()))
        }
        other => Err(AppError::invalid(format!(
            "拒绝未知 XML 命名实体（&{other};），防止 XXE/实体注入"
        ))),
    }
}

/// Converts Excel column letters (`A`, `B`, `AA`) to 0-based index.
fn col_letters_to_index(letters: &str) -> Option<usize> {
    let mut idx = 0usize;
    let mut any = false;
    for b in letters.bytes() {
        if b.is_ascii_alphabetic() {
            any = true;
            let digit = (b.to_ascii_uppercase() - b'A') as usize + 1;
            idx = idx.checked_mul(26)?.checked_add(digit)?;
        } else {
            break;
        }
    }
    if any {
        Some(idx - 1)
    } else {
        None
    }
}

fn parse_cell_ref(cell_ref: &str) -> (Option<usize>, Option<usize>) {
    let alpha_len = cell_ref
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    let col = if alpha_len > 0 {
        col_letters_to_index(&cell_ref[..alpha_len])
    } else {
        None
    };
    let row = cell_ref[alpha_len..].parse::<usize>().ok().and_then(|r| r.checked_sub(1));
    (row, col)
}

struct ParsedSheet {
    rows: Vec<Vec<String>>,
    col_count: usize,
    formula_count: usize,
}

fn parse_worksheet(
    xml: &str,
    entry_name: &str,
    shared_strings: &[String],
    total_cells_so_far: &mut usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<ParsedSheet> {
    let mut reader = safe_reader(xml, entry_name)?;
    let mut guard = XmlGuard::default();
    let mut buf = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut max_col = 0usize;
    let mut formula_count = 0usize;

    let mut current_row_idx: Option<usize> = None;
    let mut current_row: Vec<String> = Vec::new();
    let mut next_col = 0usize;
    let mut in_cell = false;
    let mut cell_col = 0usize;
    let mut cell_type = String::new();
    let mut cell_has_formula = false;
    let mut cell_has_value = false;
    let mut cell_val = String::new();
    let mut in_v = false;
    let mut in_is = false;
    let mut in_t = false;
    let mut in_f = false;

    loop {
        guard.tick(entry_name)?;
        if let Some(tok) = cancel {
            if guard.events & 0x0FFF == 0 && tok.is_cancelled() {
                return Err(AppError::invalid("XLSX 解析已取消"));
            }
        }
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                guard.enter(entry_name)?;
                match local_name(e.name().as_ref()) {
                    "row" => {
                        let r_attr = attr_value(&e, "r")?
                            .and_then(|s| s.parse::<usize>().ok())
                            .and_then(|r| r.checked_sub(1));
                        current_row_idx = Some(r_attr.unwrap_or(rows.len()));
                        current_row.clear();
                        next_col = 0;
                    }
                    "c" => {
                        in_cell = true;
                        cell_has_formula = false;
                        cell_has_value = false;
                        cell_val.clear();
                        cell_type = attr_value(&e, "t")?.unwrap_or_default();
                        let parsed_col = attr_value(&e, "r")?
                            .and_then(|r| parse_cell_ref(&r).1)
                            .unwrap_or(next_col);
                        cell_col = parsed_col;
                        next_col = parsed_col + 1;
                        if cell_col >= MAX_XLSX_COLS_PER_SHEET {
                            return Err(AppError::invalid(format!(
                                "XLSX 工作表列数超过安全上限（最大 {MAX_XLSX_COLS_PER_SHEET}）"
                            )));
                        }
                    }
                    "v" if in_cell => {
                        in_v = true;
                        cell_has_value = true;
                    }
                    "is" if in_cell => in_is = true,
                    "t" if in_cell && in_is => {
                        in_t = true;
                        cell_has_value = true;
                    }
                    "f" if in_cell => {
                        in_f = true;
                        cell_has_formula = true;
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "f" && in_cell {
                    cell_has_formula = true;
                }
            }
            Ok(Event::Text(e)) if in_cell && !in_f && (in_v || (in_is && in_t)) => {
                cell_val.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) if in_cell && !in_f && (in_v || (in_is && in_t)) => {
                cell_val.push_str(&unescape_builtin_entity(e.as_ref())?);
            }
            Ok(Event::End(e)) => {
                guard.leave();
                match local_name(e.name().as_ref()) {
                    "v" => in_v = false,
                    "t" => in_t = false,
                    "is" => in_is = false,
                    "f" => in_f = false,
                    "c" => {
                        in_cell = false;
                        *total_cells_so_far += 1;
                        if *total_cells_so_far > MAX_XLSX_TOTAL_CELLS {
                            return Err(AppError::invalid(format!(
                                "XLSX 单元格总数超过安全上限（最大 {MAX_XLSX_TOTAL_CELLS}）"
                            )));
                        }
                        if cell_has_formula {
                            formula_count += 1;
                        }
                        let display = if cell_has_formula && !cell_has_value {
                            // Never execute formulas or invent missing values.
                            "[公式未计算]".to_owned()
                        } else {
                            match cell_type.as_str() {
                                "s" => cell_val
                                    .trim()
                                    .parse::<usize>()
                                    .ok()
                                    .and_then(|idx| shared_strings.get(idx))
                                    .cloned()
                                    .unwrap_or_default(),
                                "b" => if cell_val.trim() == "1" {
                                    "TRUE".to_owned()
                                } else {
                                    "FALSE".to_owned()
                                },
                                _ => cell_val.clone(),
                            }
                        };
                        while current_row.len() <= cell_col {
                            current_row.push(String::new());
                        }
                        current_row[cell_col] = display;
                        if cell_col + 1 > max_col {
                            max_col = cell_col + 1;
                        }
                    }
                    "row" => {
                        let target_idx = current_row_idx.take().unwrap_or(rows.len());
                        if target_idx >= MAX_XLSX_ROWS_PER_SHEET {
                            return Err(AppError::invalid(format!(
                                "XLSX 工作表行数超过安全上限（最大 {MAX_XLSX_ROWS_PER_SHEET}）"
                            )));
                        }
                        while rows.len() < target_idx {
                            rows.push(Vec::new());
                        }
                        rows.push(std::mem::take(&mut current_row));
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(AppError::invalid(format!("工作表 XML 解析失败（{entry_name}）：{e}"))),
            _ => {}
        }
        buf.clear();
    }

    Ok(ParsedSheet {
        rows,
        col_count: max_col,
        formula_count,
    })
}

pub fn parse_preview(
    bytes: &[u8],
    sample_rows_limit: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<XlsxPreview> {
    let mut warnings = Vec::new();
    let (mut zip, sheets, shared_strings) = validate_and_open_xlsx(bytes, &mut warnings)?;
    let mut total_cells = 0usize;
    let mut total_formulas = 0usize;
    let mut meta_list = Vec::with_capacity(sheets.len());

    for (index, sheet) in sheets.iter().enumerate() {
        let Some(xml) = zip.read_entry_utf8_ci(&sheet.zip_path)? else {
            warnings.push(format!("工作表「{}」缺少对应 XML 内容，已跳过", sheet.name));
            continue;
        };
        let parsed = parse_worksheet(&xml, &sheet.zip_path, &shared_strings, &mut total_cells, cancel)?;
        total_formulas += parsed.formula_count;
        let sample_rows = parsed
            .rows
            .iter()
            .take(sample_rows_limit.max(1))
            .cloned()
            .collect();
        meta_list.push(XlsxSheetMeta {
            index,
            name: sheet.name.clone(),
            row_count: parsed.rows.len(),
            col_count: parsed.col_count,
            has_formulas: parsed.formula_count > 0,
            sample_rows,
        });
    }

    if total_formulas > 0 {
        warnings.push(format!(
            "工作簿包含 {total_formulas} 个公式单元格；仅读取缓存值，绝不执行公式"
        ));
    }

    Ok(XlsxPreview {
        sheets: meta_list,
        total_cells,
        formula_cell_count: total_formulas,
        warnings,
    })
}

/// Extracts an explicit 1-based inclusive row/column slice from the selected sheet.
pub fn extract_sheet_slice(
    bytes: &[u8],
    sheet_index: usize,
    row_start: usize,
    row_end: usize,
    col_start: usize,
    col_end: usize,
    cancel: Option<&CancellationToken>,
) -> AppResult<XlsxSlice> {
    if row_start == 0 || row_end < row_start || col_start == 0 || col_end < col_start {
        return Err(AppError::invalid(format!(
            "XLSX 范围无效：行 {row_start}-{row_end}，列 {col_start}-{col_end}（从 1 开始）"
        )));
    }
    let mut warnings = Vec::new();
    let (mut zip, sheets, shared_strings) = validate_and_open_xlsx(bytes, &mut warnings)?;
    let sheet = sheets
        .get(sheet_index)
        .ok_or_else(|| AppError::invalid(format!("工作表序号超出范围：{sheet_index}")))?;
    let xml = zip
        .read_entry_utf8_ci(&sheet.zip_path)?
        .ok_or_else(|| AppError::invalid(format!("工作表「{}」内容缺失", sheet.name)))?;
    let mut total_cells = 0usize;
    let parsed = parse_worksheet(&xml, &sheet.zip_path, &shared_strings, &mut total_cells, cancel)?;

    let total_rows = parsed.rows.len();
    let total_cols = parsed.col_count;
    if total_rows == 0 || total_cols == 0 {
        return Err(AppError::invalid(format!("工作表「{}」没有可读数据", sheet.name)));
    }
    if row_start > total_rows || col_start > total_cols {
        return Err(AppError::invalid(format!(
            "所选范围超出工作表「{}」边界（总 {total_rows} 行 × {total_cols} 列）",
            sheet.name
        )));
    }
    let actual_row_end = row_end.min(total_rows);
    let actual_col_end = col_end.min(total_cols);

    let slice_row = |row: &[String]| -> Vec<String> {
        (col_start - 1..actual_col_end)
            .map(|c| row.get(c).cloned().unwrap_or_default())
            .collect()
    };

    // Always preserve row 1 headers in the markdown table (matching `parse_csv.rs`)
    // so header-column correspondence is never lost when slicing rows > 1.
    let headers = slice_row(&parsed.rows[0]);
    let data_start_idx = if row_start == 1 { 1 } else { row_start - 1 };
    let body_rows: Vec<Vec<String>> = parsed
        .rows
        .iter()
        .skip(data_start_idx.min(total_rows))
        .take(actual_row_end.saturating_sub(data_start_idx))
        .map(|r| slice_row(r))
        .collect();
    let selected: Vec<Vec<String>> = if row_start == 1 {
        std::iter::once(headers.clone())
            .chain(body_rows.iter().cloned())
            .collect()
    } else {
        body_rows.clone()
    };
    let markdown_table = format_markdown_table(&headers, &body_rows);
    if parsed.formula_count > 0 {
        warnings.push(format!(
            "工作表含 {} 个公式单元格；仅读取已有缓存值，绝不执行公式",
            parsed.formula_count
        ));
    }

    Ok(XlsxSlice {
        sheet_index,
        sheet_name: sheet.name.clone(),
        row_start,
        row_end: actual_row_end,
        col_start,
        col_end: actual_col_end,
        total_rows,
        total_cols,
        rows: selected,
        markdown_table,
        formula_cell_count: parsed.formula_count,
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

    fn build_minimal_xlsx(shared_strings: &str, sheet_xml: &str) -> Vec<u8> {
        let ct = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
</Types>"#;
        let wb = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="销售明细" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
        let rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#;
        build_stored_zip(&[
            ("[Content_Types].xml", ct),
            ("xl/workbook.xml", wb.as_bytes()),
            ("xl/_rels/workbook.xml.rels", rels),
            ("xl/sharedStrings.xml", shared_strings.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet_xml.as_bytes()),
        ])
    }

    #[test]
    fn unescape_handles_numeric_char_refs_and_rejects_unknown_entities() {
        assert_eq!(unescape_builtin_entity("amp").unwrap(), "&");
        assert_eq!(unescape_builtin_entity("lt").unwrap(), "<");
        assert_eq!(unescape_builtin_entity("#10").unwrap(), "\n");
        assert_eq!(unescape_builtin_entity("#xA").unwrap(), "\n");
        assert_eq!(unescape_builtin_entity("#160").unwrap(), "\u{00A0}");
        assert_eq!(unescape_builtin_entity("#x2019").unwrap(), "\u{2019}");
        assert!(unescape_builtin_entity("#0").is_err());
        assert!(unescape_builtin_entity("#x110000").is_err());
        assert!(unescape_builtin_entity("xxe").is_err());
    }

    #[test]
    fn xlsx_slice_preserves_row1_headers_and_decodes_char_refs() {
        let ss = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si><t>城市</t></si>
  <si><t>销售额</t></si>
  <si><t>上海&#160;A&#x2019;s&#10;Line2</t></si>
  <si><t>北京</t></si>
</sst>"#;
        let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
    <row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>100</v></c></row>
    <row r="3"><c r="A3" t="s"><v>3</v></c><c r="B3"><v>200</v></c></row>
  </sheetData>
</worksheet>"#;
        let bytes = build_minimal_xlsx(ss, sheet);
        let slice = extract_sheet_slice(&bytes, 0, 2, 3, 1, 2, None).unwrap();
        assert_eq!(slice.sheet_name, "销售明细");
        assert!(slice.markdown_table.starts_with("| 城市 | 销售额 |"));
        assert!(slice.markdown_table.contains("上海\u{00A0}A\u{2019}s Line2"));
        assert!(slice.markdown_table.contains("| 北京 | 200 |"));
    }

    const CT_XML: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
</Types>"#;

    fn rels_with_target(target: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="{target}"/>
</Relationships>"#
        )
    }

    fn rels_standard() -> String {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#
            .to_owned()
    }

    fn build_xlsx_entries(
        workbook: &str,
        rels: &str,
        shared: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Vec<u8> {
        let mut entries: Vec<(&str, &[u8])> = Vec::new();
        entries.push(("[Content_Types].xml", CT_XML));
        entries.push(("xl/workbook.xml", workbook.as_bytes()));
        entries.push(("xl/_rels/workbook.xml.rels", rels.as_bytes()));
        if let Some(ss) = shared {
            entries.push(("xl/sharedStrings.xml", ss.as_bytes()));
        }
        for (name, content) in extra {
            entries.push((*name, content.as_bytes()));
        }
        build_stored_zip(&entries)
    }

    fn basic_workbook() -> &'static str {
        r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#
    }

    #[test]
    fn workbook_rels_sheet_refs_and_validation_errors() {
        let wb = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sales" sheetId="1" r:id="rId1"></sheet>
    <sheet name="Unknown" sheetId="2" r:id="rIdMissing"/>
  </sheets>
</workbook>"#;
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/>
</Relationships>"#
        );
        let bytes = build_xlsx_entries(
            wb,
            &rels,
            Some("<sst><si><t>Hi</t></si></sst>"),
            &[
                ("xl/worksheets/_rels/sheet1.xml.rels", "<Relationships></Relationships>"),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData></worksheet>"#,
                ),
            ],
        );
        let preview = parse_preview(&bytes, 10, None).unwrap();
        assert_eq!(preview.sheets.len(), 1);
        assert_eq!(preview.sheets[0].name, "Sales");
        assert_eq!(preview.sheets[0].sample_rows[0][0], "Hi");

        let missing_rels = rels_with_target("worksheets/sheet1.xml");
        let missing_wb = build_stored_zip(&[
            ("[Content_Types].xml", CT_XML),
            ("xl/_rels/workbook.xml.rels", missing_rels.as_bytes()),
        ]);
        assert!(parse_preview(&missing_wb, 10, None)
            .unwrap_err()
            .message
            .contains("缺少 xl/workbook.xml"));

        let empty_wb = br#"<workbook><sheets></sheets></workbook>"#;
        let no_sheets = build_xlsx_entries(
            std::str::from_utf8(empty_wb).unwrap(),
            &rels_standard(),
            None,
            &[],
        );
        assert!(parse_preview(&no_sheets, 10, None)
            .unwrap_err()
            .message
            .contains("未包含任何工作表"));

        let mut many_wb = String::from(
            r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#,
        );
        for i in 0..=MAX_XLSX_SHEETS {
            many_wb.push_str(&format!(
                r#"<sheet name="S{i}" sheetId="{i}" r:id="rId1"/>"#
            ));
        }
        many_wb.push_str("</sheets></workbook>");
        let too_many = build_xlsx_entries(
            &many_wb,
            &rels_with_target("worksheets/sheet1.xml"),
            None,
            &[("xl/worksheets/sheet1.xml", "<worksheet><sheetData/></worksheet>")],
        );
        assert!(parse_preview(&too_many, 10, None)
            .unwrap_err()
            .message
            .contains("工作表数量超过安全上限"));

        let malformed = build_xlsx_entries(
            "<workbook></Other>",
            &rels_standard(),
            None,
            &[],
        );
        assert!(parse_preview(&malformed, 10, None)
            .unwrap_err()
            .message
            .contains("workbook.xml 解析失败"));
    }

    #[test]
    fn shared_strings_skip_phonetic_guides_and_reject_bad_xml() {
        let ss = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst><si><rPh><t>phonetic</t></rPh><t>A&#160;B&amp;</t></si><si><t>C</t></si></sst>"#;
        let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row></sheetData></worksheet>"#;
        let bytes = build_minimal_xlsx(ss, sheet);
        let preview = parse_preview(&bytes, 10, None).unwrap();
        assert_eq!(preview.sheets[0].sample_rows[0][0], "A\u{00A0}B&");
        assert_eq!(preview.sheets[0].sample_rows[0][1], "C");

        let bad = build_xlsx_entries(
            basic_workbook(),
            &rels_standard(),
            Some("<sst></Other>"),
            &[("xl/worksheets/sheet1.xml", "<worksheet><sheetData/></worksheet>")],
        );
        assert!(parse_preview(&bad, 10, None)
            .unwrap_err()
            .message
            .contains("sharedStrings.xml 解析失败"));
    }

    #[test]
    fn worksheet_parses_inline_entities_formulas_booleans_rows_and_errors() {
        let formula_sheet = r#"<worksheet><sheetData><row r="1"><c r="A1"><f/></c></row></sheetData></worksheet>"#;
        let preview = parse_preview(&build_minimal_xlsx("<sst/>", formula_sheet), 10, None).unwrap();
        assert_eq!(preview.formula_cell_count, 1);
        assert_eq!(preview.sheets[0].sample_rows[0][0], "[公式未计算]");

        let inline_sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>A&amp;B&#160;C</t></is></c></row></sheetData></worksheet>"#;
        let preview = parse_preview(&build_minimal_xlsx("<sst/>", inline_sheet), 10, None).unwrap();
        assert_eq!(preview.sheets[0].sample_rows[0][0], "A&B\u{00A0}C");

        let bool_sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" t="b"><v>1</v></c><c r="B1" t="b"><v>0</v></c></row></sheetData></worksheet>"#;
        let preview = parse_preview(&build_minimal_xlsx("<sst/>", bool_sheet), 10, None).unwrap();
        assert_eq!(preview.sheets[0].sample_rows[0], vec!["TRUE", "FALSE"]);

        let gap_sheet = r#"<worksheet><sheetData><row r="5"><c r="A5"><v>x</v></c></row></sheetData></worksheet>"#;
        let preview = parse_preview(&build_minimal_xlsx("<sst/>", gap_sheet), 10, None).unwrap();
        assert_eq!(preview.sheets[0].row_count, 5);
        assert_eq!(preview.sheets[0].sample_rows[4][0], "x");

        let huge_col = r#"<worksheet><sheetData><row r="1"><c r="IW1"><v>x</v></c></row></sheetData></worksheet>"#;
        assert!(parse_preview(&build_minimal_xlsx("<sst/>", huge_col), 10, None)
            .unwrap_err()
            .message
            .contains("列数超过安全上限"));

        let huge_row = r#"<worksheet><sheetData><row r="50001"><c r="A50001"><v>x</v></c></row></sheetData></worksheet>"#;
        assert!(parse_preview(&build_minimal_xlsx("<sst/>", huge_row), 10, None)
            .unwrap_err()
            .message
            .contains("行数超过安全上限"));

        let malformed = build_minimal_xlsx("<sst/>", "<worksheet></Other>");
        assert!(parse_preview(&malformed, 10, None)
            .unwrap_err()
            .message
            .contains("工作表 XML 解析失败"));

        let cancel_sheet = format!(
            "<worksheet><sheetData>{}</sheetData></worksheet>",
            "<row></row>".repeat(2100)
        );
        let cancel_bytes = build_minimal_xlsx("<sst/>", &cancel_sheet);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(parse_preview(&cancel_bytes, 10, Some(&cancel))
            .unwrap_err()
            .message
            .contains("XLSX 解析已取消"));
    }

    #[test]
    fn slice_validation_missing_sheets_empty_sheets_bounds_and_cell_ref_helpers() {
        let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c></row><row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>4</v></c></row></sheetData></worksheet>"#;
        let bytes = build_minimal_xlsx("<sst/>", sheet);

        for args in [
            (0usize, 1usize, 1usize, 1usize),
            (2, 1, 1, 1),
            (1, 1, 0, 1),
            (1, 1, 2, 1),
        ] {
            let err = extract_sheet_slice(&bytes, 0, args.0, args.1, args.2, args.3, None).unwrap_err();
            assert!(err.message.contains("XLSX 范围无效"));
        }
        assert!(extract_sheet_slice(&bytes, 5, 1, 1, 1, 1, None)
            .unwrap_err()
            .message
            .contains("工作表序号超出范围"));
        assert!(extract_sheet_slice(&bytes, 0, 5, 5, 1, 1, None)
            .unwrap_err()
            .message
            .contains("所选范围超出工作表"));
        assert!(extract_sheet_slice(&bytes, 0, 1, 1, 5, 5, None)
            .unwrap_err()
            .message
            .contains("所选范围超出工作表"));

        // Workbook references a worksheet XML file that is absent from the ZIP.
        let missing_sheet = build_xlsx_entries(
            basic_workbook(),
            &rels_with_target("worksheets/missing.xml"),
            None,
            &[],
        );
        let preview = parse_preview(&missing_sheet, 10, None).unwrap();
        assert!(preview.sheets.is_empty());
        assert!(preview
            .warnings
            .iter()
            .any(|w| w.contains("缺少对应 XML 内容")));
        assert!(extract_sheet_slice(&missing_sheet, 0, 1, 1, 1, 1, None)
            .unwrap_err()
            .message
            .contains("内容缺失"));

        let empty_sheet = build_minimal_xlsx("<sst/>", "<worksheet><sheetData></sheetData></worksheet>");
        assert!(extract_sheet_slice(&empty_sheet, 0, 1, 1, 1, 1, None)
            .unwrap_err()
            .message
            .contains("没有可读数据"));

        assert_eq!(col_letters_to_index("A"), Some(0));
        assert_eq!(col_letters_to_index("Z"), Some(25));
        assert_eq!(col_letters_to_index("AA"), Some(26));
        assert_eq!(col_letters_to_index("A1"), Some(0));
        assert_eq!(col_letters_to_index("1"), None);
        assert_eq!(col_letters_to_index(""), None);
        assert_eq!(col_letters_to_index("ZZZZZZZZZZZZZZ"), None);
        assert_eq!(parse_cell_ref("A1"), (Some(0), Some(0)));
        assert_eq!(parse_cell_ref("B12"), (Some(11), Some(1)));
        assert_eq!(parse_cell_ref("12"), (Some(11), None));
        assert_eq!(parse_cell_ref(""), (None, None));
    }

    #[test]
    fn xlsx_caps_reject_oversized_shared_strings_and_cell_totals() {
        let too_many_strings = format!(
            "<sst>{}</sst>",
            "<si></si>".repeat(MAX_XLSX_TOTAL_CELLS + 1)
        );
        let ss_bytes = build_minimal_xlsx(&too_many_strings, "<worksheet><sheetData/></worksheet>");
        assert!(parse_preview(&ss_bytes, 10, None)
            .unwrap_err()
            .message
            .contains("安全上限"));

        let too_many_cells = format!(
            "<worksheet><sheetData>{}</sheetData></worksheet>",
            "<c r=\"A1\"></c>".repeat(MAX_XLSX_TOTAL_CELLS + 1)
        );
        let cell_bytes = build_minimal_xlsx("<sst/>", &too_many_cells);
        assert!(parse_preview(&cell_bytes, 10, None)
            .unwrap_err()
            .message
            .contains("安全上限"));
    }
}
