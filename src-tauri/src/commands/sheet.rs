//! Spreadsheet (CSV/XLSX) editing, pivot aggregation, safe export, and Python-backed
//! Chart data binding commands (E03 & E04).

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactDocument, ArtifactType, ChartDataBinding, SheetPivotRow,
    SheetQueryInput, SheetQueryResult, SheetTabSpec, SheetWorkbookSpec,
};
use crate::repo;
use crate::AppState;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use tauri::State;

/// Neutralizes spreadsheet formula injection prefixes (`=`, `+`, `-`, `@`) for safe export,
/// while preserving legitimate plain negative numbers such as `-120.5`.
pub fn neutralize_formula_cell(raw: &str) -> String {
    let trimmed = raw.trim_start();
    let trigger = trimmed.starts_with('=')
        || trimmed.starts_with('+')
        || trimmed.starts_with('-')
        || trimmed.starts_with('@');
    if !trigger {
        return raw.to_owned();
    }
    if let Some(rest) = trimmed.strip_prefix('-') {
        let numeral = rest.trim();
        if !numeral.is_empty()
            && numeral.chars().all(|c| c.is_ascii_digit() || c == '.')
            && numeral.parse::<f64>().is_ok()
        {
            return raw.to_owned();
        }
    }
    format!("'{raw}")
}

fn xml_attr_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xlsx_column_ref(mut col: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.iter().rev().collect()
}

fn infer_column_types(rows: &[Vec<String>]) -> Vec<String> {
    let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut types = Vec::with_capacity(col_count);
    for col in 0..col_count {
        let mut has_num = false;
        let mut has_text = false;
        for row in rows.iter().skip(1) {
            let val = row.get(col).map(|s| s.trim()).unwrap_or("");
            if val.is_empty() {
                continue;
            }
            if val.parse::<f64>().is_ok() {
                has_num = true;
            } else {
                has_text = true;
            }
        }
        types.push(if has_num && !has_text {
            "number".into()
        } else {
            "text".into()
        });
    }
    types
}

pub fn query_sheet_workbook(
    spec: &SheetWorkbookSpec,
    query: &SheetQueryInput,
) -> AppResult<SheetQueryResult> {
    let tab = if let Some(ref name) = query.sheet_name {
        spec.sheets
            .iter()
            .find(|s| s.name == *name)
            .ok_or_else(|| AppError::not_found(format!("未找到工作表 {name}")))?
    } else {
        spec.sheets
            .first()
            .ok_or_else(|| AppError::invalid("工作簿没有任何工作表"))?
    };

    let data_rows: Vec<Vec<String>> = tab
        .cells
        .iter()
        .skip(1)
        .filter(|row| {
            query.filters.iter().all(|f| {
                let cell = row.get(f.column).map(|s| s.as_str()).unwrap_or("");
                match f.op.as_str() {
                    "eq" => cell == f.value,
                    "neq" => cell != f.value,
                    "contains" => cell.contains(&f.value),
                    "gt" => cell
                        .parse::<f64>()
                        .ok()
                        .zip(f.value.parse::<f64>().ok())
                        .is_some_and(|(a, b)| a > b),
                    "gte" => cell
                        .parse::<f64>()
                        .ok()
                        .zip(f.value.parse::<f64>().ok())
                        .is_some_and(|(a, b)| a >= b),
                    _ => true,
                }
            })
        })
        .cloned()
        .collect();

    let mut pivot_rows = Vec::new();
    let mut total = 0.0f64;

    if let Some(ref pivot) = query.pivot {
        let mut groups: BTreeMap<String, (f64, u64)> = BTreeMap::new();
        for row in &data_rows {
            let key = row
                .get(pivot.group_by)
                .cloned()
                .unwrap_or_else(|| "(空)".into());
            let val = row
                .get(pivot.value_column)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(0.0);
            let entry = groups.entry(key).or_insert((0.0, 0));
            entry.0 += val;
            entry.1 += 1;
            total += val;
        }
        for (group_key, (sum, count)) in groups {
            let value = match pivot.agg.as_str() {
                "avg" => {
                    if count > 0 {
                        sum / (count as f64)
                    } else {
                        0.0
                    }
                }
                "count" => count as f64,
                _ => sum,
            };
            pivot_rows.push(SheetPivotRow {
                group_key,
                value,
                count,
            });
        }
    }

    Ok(SheetQueryResult {
        filtered_rows: data_rows,
        pivot_rows,
        total,
    })
}

fn encode_csv_rows(rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for row in rows {
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let safe = neutralize_formula_cell(cell);
            if safe.contains(',') || safe.contains('"') || safe.contains('\n') {
                out.push('"');
                out.push_str(&safe.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(&safe);
            }
        }
        out.push('\n');
    }
    out
}

/// Parses raw CSV, XLSX (base64 or bytes), or workbook JSON into a structured `SheetWorkbookSpec`.
pub fn parse_sheet_input(format: &str, raw_content: &str) -> AppResult<SheetWorkbookSpec> {
    match format.to_ascii_lowercase().as_str() {
        "csv" => {
            let (rows, _) = crate::attachments::parse_csv::parse_records(raw_content, ',', None)?;
            let column_types = infer_column_types(&rows);
            let tab = SheetTabSpec {
                name: "Sheet1".into(),
                column_types: column_types.clone(),
                cells: rows.clone(),
            };
            Ok(SheetWorkbookSpec {
                sheets: vec![tab],
                column_types,
                cells: rows,
                warnings: Vec::new(),
            })
        }
        "xlsx" => {
            let trimmed = raw_content.trim();
            if trimmed.is_empty() {
                return Err(AppError::invalid("XLSX 内容不能为空"));
            }
            // Security boundary (E03 / Q02-07): never read arbitrary local filesystem paths.
            if trimmed.contains('\\')
                || trimmed.starts_with('/')
                || trimmed.contains("..")
                || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':')
            {
                return Err(AppError::invalid(
                    "出于文件安全边界限制，禁止直接传入本机文件路径，请传入 Base64 编码的 XLSX 内容",
                ));
            }
            let stripped = trimmed
                .strip_prefix("data:application/vnd.openxmlformats-officedocument.spreadsheetml.sheet;base64,")
                .unwrap_or(trimmed);
            let xlsx_bytes = BASE64_STANDARD
                .decode(stripped)
                .map_err(|_| AppError::invalid("XLSX 内容不是合法的 Base64 字节数据"))?;
            if xlsx_bytes.len() > 20 * 1024 * 1024 {
                return Err(AppError::invalid("XLSX 文件超过 20MB 大小限制"));
            }
            let preview = crate::attachments::parse_xlsx::parse_preview(&xlsx_bytes, 1, None)?;
            let mut tabs = Vec::with_capacity(preview.sheets.len());
            let mut warnings = preview.warnings;
            for meta in &preview.sheets {
                if meta.row_count == 0 || meta.col_count == 0 {
                    tabs.push(SheetTabSpec {
                        name: meta.name.clone(),
                        column_types: Vec::new(),
                        cells: Vec::new(),
                    });
                    continue;
                }
                let slice = crate::attachments::parse_xlsx::extract_sheet_slice(
                    &xlsx_bytes,
                    meta.index,
                    1,
                    meta.row_count,
                    1,
                    meta.col_count,
                    None,
                )?;
                let col_types = infer_column_types(&slice.rows);
                for w in slice.warnings {
                    if !warnings.contains(&w) {
                        warnings.push(w);
                    }
                }
                tabs.push(SheetTabSpec {
                    name: meta.name.clone(),
                    column_types: col_types,
                    cells: slice.rows,
                });
            }
            let first_types = tabs.first().map(|t| t.column_types.clone()).unwrap_or_default();
            let first_cells = tabs.first().map(|t| t.cells.clone()).unwrap_or_default();
            Ok(SheetWorkbookSpec {
                sheets: tabs,
                column_types: first_types,
                cells: first_cells,
                warnings,
            })
        }
        "json" => serde_json::from_str::<SheetWorkbookSpec>(raw_content)
            .map_err(|e| AppError::invalid(format!("工作簿 JSON 无效：{e}"))),
        other => Err(AppError::invalid(format!("不支持的表格导入格式：{other}"))),
    }
}

#[tauri::command]
pub fn sheet_import_file(
    state: State<'_, AppState>,
    conversation_id: String,
    title: String,
    format: String,
    raw_content: String,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let workbook = parse_sheet_input(&format, &raw_content)?;
    let summary = format!("导入 {} 表格（{} 个工作表）", format.to_ascii_uppercase(), workbook.sheets.len());
    repo::artifact::create_with_summary(
        &conn,
        &state.data_dir,
        &conversation_id,
        ArtifactType::Sheet,
        &title,
        &serde_json::to_string_pretty(&workbook)?,
        None,
        "user",
        Some(&summary),
        None,
        None,
        None,
        None,
    )
}

/// Marks every chart data binding that depends on `artifact_id` (either as the source sheet
/// dataset or as the bound chart artifact) as stale. Callers own the surrounding SQLite
/// transaction so artifact writes and stale marking commit or roll back atomically.
pub(crate) fn mark_chart_bindings_stale(
    conn: &rusqlite::Connection,
    artifact_id: &str,
) -> AppResult<usize> {
    let changed = conn.execute(
        "UPDATE chart_data_bindings SET stale = 1, updated_at = ?1
         WHERE dataset_artifact_id = ?2 OR artifact_id = ?2",
        params![repo::now_ms(), artifact_id],
    )?;
    Ok(changed)
}

fn cleanup_created_files(paths: &[std::path::PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

pub fn sheet_update_cells_inner(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    conversation_id: &str,
    artifact_id: &str,
    base_version_id: &str,
    workbook: &SheetWorkbookSpec,
) -> AppResult<ArtifactDocument> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files: Vec<std::path::PathBuf> = Vec::new();
    let result = (|| -> AppResult<ArtifactDocument> {
        let doc = repo::artifact::read_scoped(
            &tx,
            data_dir,
            conversation_id,
            artifact_id,
            Some(base_version_id),
        )?;
        if doc.r#type != ArtifactType::Sheet {
            return Err(AppError::invalid("仅支持编辑表格类型作品"));
        }
        let updated = repo::artifact::update_with_options_in_tx(
            &tx,
            data_dir,
            artifact_id,
            base_version_id,
            &serde_json::to_string_pretty(workbook)?,
            None,
            "user",
            Some("更新表格单元格"),
            None,
            None,
            None,
            None,
            None,
            &mut created_files,
        )?;
        // E04: mark bound charts stale in the same transaction as the sheet version write.
        if updated.version_id != base_version_id {
            mark_chart_bindings_stale(&tx, artifact_id)?;
        }
        Ok(updated)
    })();
    match result {
        Ok(updated) => {
            tx.commit()?;
            Ok(updated)
        }
        Err(err) => {
            drop(tx);
            cleanup_created_files(&created_files);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn sheet_update_cells(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    workbook: SheetWorkbookSpec,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    sheet_update_cells_inner(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &base_version_id,
        &workbook,
    )
}

#[tauri::command]
pub fn sheet_query_pivot(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: Option<String>,
    query: SheetQueryInput,
) -> AppResult<SheetQueryResult> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        version_id.as_deref(),
    )?;
    let spec: SheetWorkbookSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("表格数据结构无效：{e}")))?;
    query_sheet_workbook(&spec, &query)
}

fn build_sheet_xlsx_entries(
    spec: &SheetWorkbookSpec,
) -> BTreeMap<String, crate::backup::archive::ArchiveSource> {
    // Minimal valid OOXML .xlsx package via safe atomic ZIP writer
    let mut entries: BTreeMap<String, crate::backup::archive::ArchiveSource> = BTreeMap::new();
    entries.insert(
        "[Content_Types].xml".to_owned(),
        crate::backup::archive::ArchiveSource::Bytes(
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.to_vec(),
        ),
    );
    entries.insert(
        "_rels/.rels".to_owned(),
        crate::backup::archive::ArchiveSource::Bytes(
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_vec(),
        ),
    );
    let mut sheets_xml = String::new();
    let mut rels_xml = String::new();
    let mut sheet_overrides = String::new();
    for (idx, tab) in spec.sheets.iter().enumerate() {
        let n = idx + 1;
        sheets_xml.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
            xml_attr_escape(&tab.name)
        ));
        rels_xml.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
        ));
        sheet_overrides.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
        let mut rows_xml = String::new();
        for (ri, row) in tab.cells.iter().enumerate() {
            rows_xml.push_str(&format!("<row r=\"{}\">", ri + 1));
            for (ci, cell) in row.iter().enumerate() {
                let safe = neutralize_formula_cell(cell)
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                let cell_ref = format!("{}{}", xlsx_column_ref(ci), ri + 1);
                rows_xml.push_str(&format!(
                    "<c r=\"{cell_ref}\" t=\"inlineStr\"><is><t>{safe}</t></is></c>"
                ));
            }
            rows_xml.push_str("</row>");
        }
        let ws = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{rows_xml}</sheetData></worksheet>"
        );
        entries.insert(
            format!("xl/worksheets/sheet{n}.xml"),
            crate::backup::archive::ArchiveSource::Bytes(ws.into_bytes()),
        );
    }
    entries.insert(
        "[Content_Types].xml".to_owned(),
        crate::backup::archive::ArchiveSource::Bytes(
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{sheet_overrides}</Types>"
            )
            .into_bytes(),
        ),
    );
    let wb = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>{sheets_xml}</sheets></workbook>"
    );
    let wb_rels = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rels_xml}</Relationships>"
    );
    entries.insert(
        "xl/workbook.xml".into(),
        crate::backup::archive::ArchiveSource::Bytes(wb.into_bytes()),
    );
    entries.insert(
        "xl/_rels/workbook.xml.rels".into(),
        crate::backup::archive::ArchiveSource::Bytes(wb_rels.into_bytes()),
    );
    entries
}

#[tauri::command]
pub fn sheet_export_file(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    target_path: String,
    format: String,
    allow_overwrite: Option<bool>,
) -> AppResult<Value> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        None,
    )?;
    let spec: SheetWorkbookSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("表格数据结构无效：{e}")))?;
    let overwrite = allow_overwrite.unwrap_or(false);
    let mut warnings: Vec<String> = Vec::new();
    let validated = crate::export::path_guard::validate_export_path(&target_path, overwrite)?;

    if format.eq_ignore_ascii_case("csv") {
        if spec.sheets.len() > 1 {
            warnings.push("CSV 仅保留首个工作表，其余工作表与格式信息将丢失".into());
        }
        let rows = spec
            .sheets
            .first()
            .map(|s| s.cells.as_slice())
            .unwrap_or(spec.cells.as_slice());
        let csv_text = encode_csv_rows(rows);
        crate::export::path_guard::atomic_write_bytes(&validated, csv_text.as_bytes(), overwrite)?;
        return Ok(json!({
            "path": validated.target_path.to_string_lossy(),
            "format": "csv",
            "warnings": warnings,
        }));
    }

    let entries = build_sheet_xlsx_entries(&spec);
    crate::backup::archive::write_zip_archive_with_overwrite(
        Path::new(&validated.target_path),
        &entries,
        crate::backup::archive::ArchiveLimits::default(),
        overwrite,
    )?;
    Ok(json!({
        "path": validated.target_path.to_string_lossy(),
        "format": "xlsx",
        "warnings": warnings,
    }))
}

// ---------------------------------------------------------------- E04: Python Analysis & Chart Binding

/// Parses A1-style column reference (e.g. A, C, AA) into a 0-based index.
fn column_letters_to_index(letters: &str) -> Option<usize> {
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut idx = 0usize;
    for ch in letters.bytes() {
        idx = idx * 26 + (ch.to_ascii_uppercase() - b'A' + 1) as usize;
    }
    Some(idx.saturating_sub(1))
}

/// Parses `"A1:C4"` or `"SheetName!A1:C4"` into (optional sheet, r0, c0, r1, c1) inclusive 0-based.
pub(crate) fn parse_sheet_range(
    range: &str,
) -> Option<(Option<String>, usize, usize, usize, usize)> {
    let raw = range.trim();
    if raw.is_empty() {
        return None;
    }
    let (sheet, cells_ref) = match raw.rsplit_once('!') {
        Some((s, r)) => (Some(s.trim_matches('\'').to_owned()), r),
        None => (None, raw),
    };
    let (start, end) = cells_ref.split_once(':').unwrap_or((cells_ref, cells_ref));
    let parse_ref = |s: &str| -> Option<(usize, usize)> {
        let s = s.trim();
        let col_len = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
        if col_len == 0 {
            return None;
        }
        let col = column_letters_to_index(&s[..col_len])?;
        let row: usize = s[col_len..].trim().parse().ok()?;
        if row == 0 {
            return None;
        }
        Some((row - 1, col))
    };
    let (r0, c0) = parse_ref(start)?;
    let (r1, c1) = parse_ref(end)?;
    Some((sheet, r0.min(r1), c0.min(c1), r0.max(r1), c0.max(c1)))
}

/// Slices a workbook to the requested range (sheet + row/col bounds), preserving the header row
/// when the range starts at row 1 so queries/pivots and Python scripts only see authorized cells.
pub(crate) fn slice_workbook_by_range(
    spec: &SheetWorkbookSpec,
    range: &str,
    fallback_sheet: Option<&str>,
) -> AppResult<SheetWorkbookSpec> {
    let Some((sheet_name, r0, c0, r1, c1)) = parse_sheet_range(range) else {
        return Ok(spec.clone());
    };
    let wanted = sheet_name.as_deref().or(fallback_sheet);
    let tab = match wanted {
        Some(name) => spec
            .sheets
            .iter()
            .find(|s| s.name == name)
            .ok_or_else(|| AppError::not_found(format!("未找到工作表 {name}")))?,
        None => spec
            .sheets
            .first()
            .ok_or_else(|| AppError::invalid("工作簿没有任何工作表"))?,
    };
    let max_cols = tab.cells.iter().map(Vec::len).max().unwrap_or(0);
    let c_end = (c1 + 1).min(max_cols.max(c0 + 1));
    let mut filtered_cells: Vec<Vec<String>> = Vec::new();
    if r0 > 0 {
        // Preserve the header row (row 0) so column names and indices remain meaningful.
        if let Some(header) = tab.cells.first() {
            let mut row = header[c0.min(header.len())..c_end.min(header.len())].to_vec();
            while row.len() < c_end.saturating_sub(c0) {
                row.push(String::new());
            }
            filtered_cells.push(row);
        }
    }
    for row in tab.cells.iter().skip(r0).take(r1.saturating_sub(r0) + 1) {
        let start = c0.min(row.len());
        let end = c_end.min(row.len());
        let mut slice = row[start..end].to_vec();
        while slice.len() < c_end.saturating_sub(c0) {
            slice.push(String::new());
        }
        filtered_cells.push(slice);
    }
    let spec = SheetWorkbookSpec {
        sheets: vec![SheetTabSpec {
            name: tab.name.clone(),
            column_types: tab.column_types.clone(),
            cells: filtered_cells.clone(),
        }],
        column_types: spec.column_types.clone(),
        cells: filtered_cells,
        warnings: spec.warnings.clone(),
    };
    Ok(spec)
}

/// Runs a user-supplied Python analysis script against a read-only authorized slice of
/// the workbook inside the isolated Wasmtime CPython sandbox (`crate::compute::execute_python`).
/// Enforces timeout termination and never mutates the source sheet artifact.
pub async fn run_python_sheet_analysis_inner(
    doc: &ArtifactDocument,
    range: &str,
    script: &str,
    query: &SheetQueryInput,
    timeout_ms: Option<u64>,
) -> AppResult<Value> {
    if script.trim().is_empty() {
        return Err(AppError::invalid("Python 分析脚本不能为空"));
    }
    let spec: SheetWorkbookSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("源表格式无效：{e}")))?;
    let sliced_spec = slice_workbook_by_range(&spec, range, query.sheet_name.as_deref())?;
    let pivot = query_sheet_workbook(&sliced_spec, query)?;
    let slice_payload = json!({
        "artifactId": doc.id,
        "datasetVersion": doc.version_id,
        "range": range,
        "sheetName": query.sheet_name,
        "rows": pivot.filtered_rows,
        "pivotRows": pivot.pivot_rows,
        "total": pivot.total,
    });
    let input_json = serde_json::to_string(&slice_payload)?;
    let req = crate::compute::ComputeExecRequest {
        code: script.to_owned(),
        input_data: Some(input_json),
        input_label: Some(format!("{}:{}", doc.title, range)),
        timeout_ms: Some(timeout_ms.unwrap_or(5_000)),
    };
    let detail = crate::compute::execute_python(req, tokio_util::sync::CancellationToken::new()).await;
    match detail.status {
        crate::contract::ComputeRunStatus::Ok => {}
        crate::contract::ComputeRunStatus::Timeout => {
            return Err(AppError::invalid(
                "Python 分析超时，隔离沙箱进程已强制终止，源表格未被修改",
            ));
        }
        crate::contract::ComputeRunStatus::Cancelled => {
            return Err(AppError::invalid("Python 分析已取消，源表格未被修改"));
        }
        crate::contract::ComputeRunStatus::RuntimeError => {
            return Err(AppError::invalid(format!(
                "Python 沙箱执行失败：{}",
                if detail.stderr.trim().is_empty() {
                    "未知运行时错误"
                } else {
                    detail.stderr.trim()
                }
            )));
        }
        _ => {
            return Err(AppError::invalid(
                "当前环境无法启用隔离 Python 沙箱，已拒绝在宿主机直接执行脚本",
            ));
        }
    }
    let script_hash = format!("{:x}", Sha256::digest(script.as_bytes()));
    Ok(json!({
        "datasetVersion": doc.version_id,
        "range": range,
        "scriptHash": script_hash,
        "pivotRows": pivot.pivot_rows,
        "total": pivot.total,
        "stdout": detail.stdout,
        "stderr": detail.stderr,
        "structuredResult": detail.structured_result,
        "durationMs": detail.duration_ms,
        "verified": detail.verified,
        "isolated": true,
    }))
}

#[tauri::command]
pub async fn sheet_run_python_analysis(
    state: State<'_, AppState>,
    conversation_id: String,
    dataset_artifact_id: String,
    range: String,
    script: String,
    query: SheetQueryInput,
) -> AppResult<Value> {
    let doc = {
        let conn = lock_db(&state)?;
        repo::artifact::read_scoped(
            &conn,
            &state.data_dir,
            &conversation_id,
            &dataset_artifact_id,
            None,
        )?
    };
    run_python_sheet_analysis_inner(&doc, &range, &script, &query, Some(5_000)).await
}

fn read_chart_binding(conn: &rusqlite::Connection, binding_id: &str) -> AppResult<ChartDataBinding> {
    conn.query_row(
        "SELECT id, artifact_id, dataset_artifact_id, dataset_version, range_spec, script_hash, series_map_json, stale, updated_at
         FROM chart_data_bindings WHERE id = ?1",
        [binding_id],
        |r| {
            let sm_raw: String = r.get(6)?;
            let stale_i: i64 = r.get(7)?;
            Ok(ChartDataBinding {
                id: r.get(0)?,
                artifact_id: r.get(1)?,
                dataset_artifact_id: r.get(2)?,
                dataset_version: r.get(3)?,
                range: r.get(4)?,
                script_hash: r.get(5)?,
                series_map: serde_json::from_str(&sm_raw).unwrap_or(Value::Null),
                stale: stale_i != 0,
                updated_at: r.get(8)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| AppError::not_found("图表数据绑定不存在"))
}

#[tauri::command]
pub fn chart_data_binding_get(
    state: State<'_, AppState>,
    binding_id: String,
) -> AppResult<ChartDataBinding> {
    let conn = lock_db(&state)?;
    read_chart_binding(&conn, &binding_id)
}

pub(crate) fn chart_bind_dataset_inner(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    artifact_id: String,
    dataset_artifact_id: Option<String>,
    dataset_version: String,
    range: String,
    script_hash: String,
    series_map: Value,
) -> AppResult<ChartDataBinding> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files: Vec<std::path::PathBuf> = Vec::new();
    let result = (|| -> AppResult<ChartDataBinding> {
        let chart = repo::artifact::read(&tx, data_dir, &artifact_id, None)?;
        if chart.r#type != ArtifactType::Chart {
            return Err(AppError::invalid("仅图表作品可绑定数据源"));
        }
        let dataset_id = dataset_artifact_id
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| AppError::invalid("缺少数据源表格作品"))?;
        if dataset_id == artifact_id {
            return Err(AppError::invalid("图表不能绑定自身作为数据源"));
        }
        let dataset = repo::artifact::read(
            &tx,
            data_dir,
            &dataset_id,
            Some(&dataset_version),
        )?;
        if dataset.r#type != ArtifactType::Sheet {
            return Err(AppError::invalid("图表数据源必须是表格作品"));
        }
        if parse_sheet_range(&range).is_none() {
            return Err(AppError::invalid("无效的数据范围，应为 A1:C4 或 Sheet1!A1:C4"));
        }
        if !series_map.is_object() {
            return Err(AppError::invalid("seriesMap 必须是 JSON 对象"));
        }
        let now = repo::now_ms();
        let id = repo::new_id();
        tx.execute(
            "INSERT INTO chart_data_bindings
             (id, artifact_id, dataset_artifact_id, dataset_version, range_spec, script_hash, series_map_json, stale, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
            params![
                id,
                artifact_id,
                Some(dataset_id.clone()),
                dataset_version,
                range,
                script_hash,
                serde_json::to_string(&series_map)?,
                now,
            ],
        )?;
        // Record datasetBindingId in the chart content so the renderer can discover the live binding.
        let mut chart_spec: Value = serde_json::from_str(&chart.content)
            .map_err(|e| AppError::invalid(format!("图表配置无效：{e}")))?;
        if let Some(obj) = chart_spec.as_object_mut() {
            obj.insert("datasetBindingId".into(), json!(id));
            let serialized = serde_json::to_string_pretty(&chart_spec)?;
            crate::artifact_spec::validate_chart_json(&serialized)?;
            repo::artifact::update_with_options_in_tx(
                &tx,
                data_dir,
                &artifact_id,
                &chart.version_id,
                &serialized,
                None,
                "user",
                Some("绑定图表数据源"),
                None,
                None,
                None,
                None,
                None,
                &mut created_files,
            )?;
        }
        // Any older binding attached to this chart is superseded by the new default binding.
        tx.execute(
            "UPDATE chart_data_bindings SET stale = 1, updated_at = ?1
             WHERE artifact_id = ?2 AND id <> ?3",
            params![now, artifact_id, id],
        )?;
        read_chart_binding(&tx, &id)
    })();
    match result {
        Ok(binding) => {
            tx.commit()?;
            Ok(binding)
        }
        Err(err) => {
            drop(tx);
            cleanup_created_files(&created_files);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn chart_bind_dataset(
    state: State<'_, AppState>,
    artifact_id: String,
    dataset_artifact_id: Option<String>,
    dataset_version: String,
    range: String,
    script_hash: String,
    series_map: Value,
) -> AppResult<ChartDataBinding> {
    let conn = lock_db(&state)?;
    chart_bind_dataset_inner(&conn, &state.data_dir, artifact_id, dataset_artifact_id, dataset_version, range, script_hash, series_map)
}


fn parse_sheet_number(raw: Option<&String>) -> f64 {
    raw.map(|s| s.replace(',', ""))
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
}

/// Recomputes kind-specific chart payload and binding seriesMap from the sliced sheet table.
/// Supports every validated ChartSpec v1 kind (line/area/bar/stackedBar, pie/donut, scatter,
/// radar, heatmap). Any invalid derived payload returns an error so the caller can roll back.
fn build_recomputed_chart_payload(
    chart_val: &mut Value,
    tab: &SheetTabSpec,
    series_map: &Value,
    dataset_version: &str,
) -> AppResult<Value> {
    let header = tab.cells.first().cloned().unwrap_or_default();
    let resolve_col = |key: Option<&str>, fallback: usize| -> usize {
        let Some(raw) = key.map(str::trim).filter(|s| !s.is_empty()) else {
            return fallback;
        };
        if let Some(num) = raw.strip_prefix("col").and_then(|n| n.parse::<usize>().ok()) {
            return num;
        }
        if let Ok(num) = raw.parse::<usize>() {
            return num;
        }
        header
            .iter()
            .position(|h| h.trim() == raw)
            .unwrap_or(fallback)
    };
    let x_col = resolve_col(series_map.get("x").and_then(|v| v.as_str()), 0);
    let y_col = resolve_col(
        series_map.get("y").and_then(|v| v.as_str()),
        if x_col == 0 { 1 } else { 0 },
    );
    let mut categories: Vec<String> = Vec::new();
    let mut values: Vec<f64> = Vec::new();
    for row in tab.cells.iter().skip(1) {
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let label = row.get(x_col).map(|s| s.trim().to_owned()).unwrap_or_default();
        let value = parse_sheet_number(row.get(y_col));
        categories.push(if label.is_empty() {
            format!("{}", categories.len() + 1)
        } else {
            label
        });
        values.push(value);
    }
    if categories.is_empty() {
        return Err(AppError::invalid("所选数据范围没有可重算的数据行"));
    }
    let series_name = header
        .get(y_col)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| series_map.get("y").and_then(|v| v.as_str()).map(ToOwned::to_owned))
        .unwrap_or_else(|| "数值".to_owned());
    let kind = chart_val
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::invalid("图表配置缺少 kind"))?
        .to_owned();
    let categories_json = json!(categories);
    let values_json = json!(values);
    let mut next_series_map = series_map.as_object().cloned().unwrap_or_default();
    next_series_map.insert(
        "x".into(),
        series_map.get("x").cloned().unwrap_or(json!("col0")),
    );
    next_series_map.insert(
        "y".into(),
        series_map.get("y").cloned().unwrap_or(json!("col1")),
    );
    next_series_map.insert("datasetVersion".into(), json!(dataset_version));
    let obj = chart_val
        .as_object_mut()
        .ok_or_else(|| AppError::invalid("图表配置必须是 JSON 对象"))?;

    match kind.as_str() {
        "line" | "area" | "bar" | "stackedBar" => {
            let series = json!([{ "name": series_name, "values": values_json }]);
            next_series_map.insert("categories".into(), categories_json.clone());
            next_series_map.insert("series".into(), series.clone());
            obj.insert("categories".into(), categories_json);
            obj.insert("series".into(), series);
        }
        "pie" | "donut" => {
            if values.iter().any(|v| *v < 0.0) {
                return Err(AppError::invalid("饼图/环形图重算值不能为负数"));
            }
            let data: Vec<Value> = categories
                .iter()
                .zip(values.iter())
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            let data_json = json!(data);
            next_series_map.insert("categories".into(), categories_json);
            next_series_map.insert("data".into(), data_json.clone());
            obj.insert("data".into(), data_json);
        }
        "scatter" => {
            let points: Vec<Value> = categories
                .iter()
                .zip(values.iter())
                .enumerate()
                .map(|(idx, (label, value))| {
                    let x = label
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .unwrap_or((idx + 1) as f64);
                    json!([x, value])
                })
                .collect();
            let series = json!([{ "name": series_name, "points": points }]);
            next_series_map.insert("categories".into(), categories_json);
            next_series_map.insert("series".into(), series.clone());
            obj.insert("series".into(), series);
        }
        "radar" => {
            if categories.len() < 3 {
                return Err(AppError::invalid("雷达图重算至少需要 3 个指标行"));
            }
            if values.iter().any(|v| *v < 0.0) {
                return Err(AppError::invalid("雷达图重算值不能为负数"));
            }
            let max_value = values.iter().cloned().fold(0.0_f64, f64::max);
            let max_value = if max_value > 0.0 && max_value.is_finite() {
                max_value
            } else {
                1.0
            };
            let indicators: Vec<Value> = categories
                .iter()
                .map(|name| json!({ "name": name, "max": max_value }))
                .collect();
            let indicators_json = json!(indicators);
            let series = json!([{ "name": series_name, "values": values_json }]);
            next_series_map.insert("categories".into(), categories_json.clone());
            next_series_map.insert("indicators".into(), indicators_json.clone());
            next_series_map.insert("series".into(), series.clone());
            obj.insert("indicators".into(), indicators_json);
            obj.insert("series".into(), series);
        }
        "heatmap" => {
            let y_categories = vec![series_name.clone()];
            let y_categories_json = json!(y_categories);
            let cells: Vec<Value> = values
                .iter()
                .enumerate()
                .map(|(idx, value)| json!([idx, 0, value]))
                .collect();
            let values_cells = json!(cells);
            next_series_map.insert("xCategories".into(), categories_json.clone());
            next_series_map.insert("yCategories".into(), y_categories_json.clone());
            next_series_map.insert("values".into(), values_cells.clone());
            obj.insert("xCategories".into(), categories_json);
            obj.insert("yCategories".into(), y_categories_json);
            obj.insert("values".into(), values_cells);
        }
        other => {
            return Err(AppError::invalid(format!(
                "不支持的图表类型，无法重算：{other}"
            )));
        }
    }

    Ok(Value::Object(next_series_map))
}

pub(crate) fn chart_recompute_binding_inner(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    binding_id: &str,
) -> AppResult<ChartDataBinding> {
    let tx = conn.unchecked_transaction()?;
    let mut created_files: Vec<std::path::PathBuf> = Vec::new();
    let result = (|| -> AppResult<ChartDataBinding> {
        let binding = read_chart_binding(&tx, binding_id)?;
        let dataset_id = binding
            .dataset_artifact_id
            .clone()
            .ok_or_else(|| AppError::invalid("该图表绑定缺少数据源"))?;
        // Always recompute from the dataset's real current version (source edits create new versions).
        let dataset = repo::artifact::read(&tx, data_dir, &dataset_id, None)?;
        if dataset.r#type != ArtifactType::Sheet {
            return Err(AppError::invalid("图表数据源必须是表格作品"));
        }
        let spec: SheetWorkbookSpec = serde_json::from_str(&dataset.content)
            .map_err(|e| AppError::invalid(format!("源表格式无效：{e}")))?;
        let sliced = slice_workbook_by_range(&spec, &binding.range, None)?;
        let tab = sliced
            .sheets
            .first()
            .ok_or_else(|| AppError::invalid("源表没有工作表"))?;
        let chart_doc = repo::artifact::read(&tx, data_dir, &binding.artifact_id, None)?;
        if chart_doc.r#type != ArtifactType::Chart {
            return Err(AppError::invalid("绑定目标不是图表作品"));
        }
        let mut chart_val: Value = serde_json::from_str(&chart_doc.content)
            .map_err(|e| AppError::invalid(format!("图表配置无效：{e}")))?;
        if chart_val.get("datasetBindingId").and_then(|v| v.as_str()) != Some(binding_id) {
            return Err(AppError::invalid("图表内容已不再引用该数据绑定，无法重算"));
        }
        let next_map =
            build_recomputed_chart_payload(&mut chart_val, tab, &binding.series_map, &dataset.version_id)?;
        let serialized = serde_json::to_string_pretty(&chart_val)?;
        crate::artifact_spec::validate_chart_json(&serialized)?;
        repo::artifact::update_with_options_in_tx(
            &tx,
            data_dir,
            &binding.artifact_id,
            &chart_doc.version_id,
            &serialized,
            None,
            "agent",
            Some("数据源更新后重算图表"),
            None,
            None,
            None,
            None,
            None,
            &mut created_files,
        )?;
        let now = repo::now_ms();
        tx.execute(
            "UPDATE chart_data_bindings
             SET dataset_version = ?1, series_map_json = ?2, stale = 0, updated_at = ?3
             WHERE id = ?4",
            params![
                dataset.version_id,
                serde_json::to_string(&next_map)?,
                now,
                binding_id,
            ],
        )?;
        read_chart_binding(&tx, binding_id)
    })();
    match result {
        Ok(binding) => {
            tx.commit()?;
            Ok(binding)
        }
        Err(err) => {
            drop(tx);
            cleanup_created_files(&created_files);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn chart_recompute_binding(
    state: State<'_, AppState>,
    binding_id: String,
    _new_dataset_version: Option<String>,
    _new_series_map: Option<Value>,
) -> AppResult<ChartDataBinding> {
    let conn = lock_db(&state)?;
    chart_recompute_binding_inner(&conn, &state.data_dir, &binding_id)
}

#[cfg(test)]
mod e03 {
    use super::*;
    use crate::contract::{ArtifactType, SheetPivotSpec};
    use std::str::FromStr;

    #[test]
    fn regression_csv_parser_handles_cjk_quoted_commas_and_empty_cells() {
        let csv = "区域,产品,销售额,备注\n华东,\"A, 旗舰版\",120,\"正常\"\n华东,\"B 标准版\",80,\n华南,\"A, 旗舰版\",200,\"=CMD|' /C calc'!A0\"\n华南,\"B 标准版\",50,\"含\"\"引号\"\"\"\n";
        let (rows, _cells) = crate::attachments::parse_csv::parse_records(csv, ',', None).unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].len(), 4);
        assert_eq!(rows[1][1], "A, 旗舰版");
        assert_eq!(rows[2][3], "");
        assert_eq!(rows[4][3], "含\"引号\"");
    }

    #[test]
    fn gap_sheet_artifact_type_and_workbook_pivot_commands() {
        assert!(
            ArtifactType::from_str("sheet").is_ok(),
            "RE03 gap: ArtifactType 尚未包含 Sheet 表格作品类型，且 commands/sheet.rs 尚未实现单元格编辑、透视汇总、双格式回读与公式注入防护"
        );
        let csv = "区域,产品,销售额,备注\n华东,\"A, 旗舰版\",120,\"正常\"\n华东,\"B 标准版\",80,\n华南,\"A, 旗舰版\",200,\"=CMD|' /C calc'!A0\"\n华南,\"B 标准版\",50,\"正常\"\n";
        let (rows, _) = crate::attachments::parse_csv::parse_records(csv, ',', None).unwrap();
        let wb = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "Sheet1".into(),
                column_types: infer_column_types(&rows),
                cells: rows.clone(),
            }],
            column_types: infer_column_types(&rows),
            cells: rows,
            warnings: Vec::new(),
        };
        let res = query_sheet_workbook(
            &wb,
            &SheetQueryInput {
                sheet_name: None,
                filters: Vec::new(),
                pivot: Some(SheetPivotSpec {
                    group_by: 0,
                    value_column: 2,
                    agg: "sum".into(),
                }),
            },
        )
        .unwrap();
        assert_eq!(res.total, 450.0);
        assert_eq!(res.pivot_rows.len(), 2);
        assert_eq!(neutralize_formula_cell("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
    }

    #[test]
    fn xlsx_roundtrip_export_and_reimport_via_parse_xlsx() {
        let dir = std::env::temp_dir().join(format!("musecanvas-e03-xlsx-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let xlsx_path = dir.join("sales.xlsx");

        let spec = SheetWorkbookSpec {
            sheets: vec![
                SheetTabSpec {
                    name: "销售汇总".into(),
                    column_types: vec!["text".into(), "number".into()],
                    cells: vec![
                        vec!["区域".into(), "销售额".into()],
                        vec!["华东".into(), "120".into()],
                        vec!["华南".into(), "280".into()],
                    ],
                },
                SheetTabSpec {
                    name: "备注表".into(),
                    column_types: vec!["text".into()],
                    cells: vec![
                        vec!["说明".into()],
                        vec!["=SUM(A1:A2)".into()],
                    ],
                },
            ],
            column_types: vec!["text".into(), "number".into()],
            cells: Vec::new(),
            warnings: Vec::new(),
        };

        // Write real OOXML XLSX package
        let mut entries: BTreeMap<String, crate::backup::archive::ArchiveSource> = BTreeMap::new();
        entries.insert(
            "[Content_Types].xml".to_owned(),
            crate::backup::archive::ArchiveSource::Bytes(
                br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.to_vec(),
            ),
        );
        entries.insert(
            "_rels/.rels".to_owned(),
            crate::backup::archive::ArchiveSource::Bytes(
                br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_vec(),
            ),
        );
        let mut sheets_xml = String::new();
        let mut rels_xml = String::new();
        for (idx, tab) in spec.sheets.iter().enumerate() {
            let n = idx + 1;
            sheets_xml.push_str(&format!("<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>", tab.name));
            rels_xml.push_str(&format!("<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"));
            let mut rows_xml = String::new();
            for (ri, row) in tab.cells.iter().enumerate() {
                rows_xml.push_str(&format!("<row r=\"{}\">", ri + 1));
                for cell in row {
                    let safe = neutralize_formula_cell(cell);
                    rows_xml.push_str(&format!("<c t=\"inlineStr\"><is><t>{safe}</t></is></c>"));
                }
                rows_xml.push_str("</row>");
            }
            let ws = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{rows_xml}</sheetData></worksheet>");
            entries.insert(format!("xl/worksheets/sheet{n}.xml"), crate::backup::archive::ArchiveSource::Bytes(ws.into_bytes()));
        }
        entries.insert("xl/workbook.xml".into(), crate::backup::archive::ArchiveSource::Bytes(format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>{sheets_xml}</sheets></workbook>").into_bytes()));
        entries.insert("xl/_rels/workbook.xml.rels".into(), crate::backup::archive::ArchiveSource::Bytes(format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rels_xml}</Relationships>").into_bytes()));
        crate::backup::archive::write_zip_archive_with_overwrite(&xlsx_path, &entries, crate::backup::archive::ArchiveLimits::default(), true).unwrap();

        // Security guard: arbitrary local filesystem path must be rejected (Q02-07)
        let arbitrary_read = parse_sheet_input("xlsx", xlsx_path.to_str().unwrap());
        assert!(
            arbitrary_read.is_err(),
            "Q02-07 RED: parse_sheet_input 不得直接读取任意本机路径，实得：{arbitrary_read:?}"
        );

        // Re-import via REAL parse_xlsx path using Base64 bytes
        let xlsx_b64 = BASE64_STANDARD.encode(std::fs::read(&xlsx_path).unwrap());
        let reimported = parse_sheet_input("xlsx", &xlsx_b64).unwrap();
        assert_eq!(reimported.sheets.len(), 2);
        assert_eq!(reimported.sheets[0].name, "销售汇总");
        assert_eq!(reimported.sheets[1].name, "备注表");
        assert_eq!(reimported.sheets[1].cells[1][0], "'=SUM(A1:A2)");

        let query = query_sheet_workbook(
            &reimported,
            &SheetQueryInput {
                sheet_name: Some("销售汇总".into()),
                filters: Vec::new(),
                pivot: Some(SheetPivotSpec {
                    group_by: 0,
                    value_column: 1,
                    agg: "sum".into(),
                }),
            },
        )
        .unwrap();
        assert_eq!(query.total, 400.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn e04_real_wasmtime_python_sandbox_executes_aggregation_and_terminates_timeout() {
        // Ensure AOT cache is configured just like compute::tests::require_runtime
        let cache_dir = std::env::temp_dir().join("musecanvas-test-cwasm-cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        crate::compute::set_cache_dir(cache_dir);

        if crate::compute::locate_runtime_paths().is_none() {
            return;
        }

        let wb = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "Sheet1".into(),
                column_types: vec!["text".into(), "number".into()],
                cells: vec![
                    vec!["区域".into(), "销售额".into()],
                    vec!["华东".into(), "120".into()],
                    vec!["华南".into(), "280".into()],
                ],
            }],
            column_types: vec!["text".into(), "number".into()],
            cells: Vec::new(),
            warnings: Vec::new(),
        };
        let orig_content = serde_json::to_string(&wb).unwrap();
        let doc = ArtifactDocument {
            id: "sheet-e04".into(),
            conversation_id: "conv-e04".into(),
            r#type: ArtifactType::Sheet,
            title: "销售数据".into(),
            version_id: "v1".into(),
            version_number: 1,
            parent_version_id: None,
            source: "user".into(),
            message_id: None,
            language: None,
            content: orig_content.clone(),
            sha256: "0".repeat(64),
            change_summary: None,
            reverted_from_version_id: None,
            created_at: 1,
        };
        let query = SheetQueryInput {
            sheet_name: Some("Sheet1".into()),
            filters: Vec::new(),
            pivot: Some(SheetPivotSpec {
                group_by: 0,
                value_column: 1,
                agg: "sum".into(),
            }),
        };

        // 1. Real Python script executes inside Wasmtime sandbox on authorized slice copy
        let script = r#"
import json
payload = INPUT_DATA if isinstance(INPUT_DATA, dict) else json.loads(INPUT_DATA)
s = sum(float(r[1]) for r in payload["rows"])
emit_result({"pythonSum": s, "rowCount": len(payload["rows"])})
print("SUM=" + str(int(s)))
"#;
        let out = run_python_sheet_analysis_inner(&doc, "A1:B3", script, &query, Some(10_000))
            .await
            .unwrap();
        assert_eq!(out["isolated"], true);
        assert_eq!(out["total"], 400.0);
        assert_eq!(out["structuredResult"]["pythonSum"], 400.0);
        assert!(out["stdout"].as_str().unwrap_or("").contains("SUM=400"));
        assert_eq!(doc.content, orig_content, "源表内容绝不可被 Python 沙箱修改");

        // 2. Infinite loop terminates on timeout and leaves source untouched
        let timeout_res = run_python_sheet_analysis_inner(
            &doc,
            "A1:B3",
            "while True:\n    pass\n",
            &query,
            Some(1_000),
        )
        .await;
        assert!(
            timeout_res.is_err(),
            "Q02-08: 超时 Python 脚本必须被强制终止并返回错误"
        );
        assert_eq!(doc.content, orig_content);
    }

    #[test]
    fn q02r2_08_e03_negative_numbers_xml_escape_and_real_xlsx_coordinates() {
        assert_eq!(neutralize_formula_cell("-120.5"), "-120.5");
        assert_eq!(neutralize_formula_cell("  -42"), "  -42");
        assert_eq!(neutralize_formula_cell("-1+2"), "'-1+2");
        assert_eq!(neutralize_formula_cell("=SUM(A1:A2)"), "'=SUM(A1:A2)");
        assert_eq!(xml_attr_escape("A&B<C>\"'"), "A&amp;B&lt;C&gt;&quot;&apos;");
        assert_eq!(xlsx_column_ref(0), "A");
        assert_eq!(xlsx_column_ref(25), "Z");
        assert_eq!(xlsx_column_ref(26), "AA");

        let spec = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "A&B<C>'D".into(),
                column_types: vec!["text".into(), "number".into()],
                cells: vec![
                    vec!["区域".into(), "金额".into()],
                    vec!["<script>".into(), "-120.5".into()],
                    vec!["=CMD()".into(), "ok & <done>".into()],
                ],
            }],
            column_types: vec!["text".into(), "number".into()],
            cells: Vec::new(),
            warnings: Vec::new(),
        };
        let entries = build_sheet_xlsx_entries(&spec);
        let as_text = |key: &str| match entries.get(key).unwrap() {
            crate::backup::archive::ArchiveSource::Bytes(bytes) => {
                String::from_utf8(bytes.clone()).unwrap()
            }
            other => panic!("unexpected archive source: {other:?}"),
        };
        let workbook_xml = as_text("xl/workbook.xml");
        assert!(workbook_xml.contains("name=\"A&amp;B&lt;C&gt;&apos;D\""));
        let sheet_xml = as_text("xl/worksheets/sheet1.xml");
        assert!(sheet_xml.contains("<c r=\"A1\" t=\"inlineStr\">"));
        assert!(sheet_xml.contains("<c r=\"B2\" t=\"inlineStr\"><is><t>-120.5</t></is></c>"));
        assert!(sheet_xml.contains("&lt;script&gt;"));
        assert!(sheet_xml.contains("'=CMD()"));
        assert!(sheet_xml.contains("ok &amp; &lt;done&gt;"));
        let content_types = as_text("[Content_Types].xml");
        assert!(content_types.contains("/xl/worksheets/sheet1.xml"));
        assert_eq!(entries.len(), 5);
    }

    #[test]
    fn q02r2_08_e04_chart_binding_stale_and_recompute_from_real_dataset_versions_and_range() {
        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-e04-bind-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "E04").unwrap();
        let wb = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "销售".into(),
                column_types: vec!["text".into(), "number".into()],
                cells: vec![
                    vec!["区域".into(), "销售额".into()],
                    vec!["华东".into(), "120".into()],
                    vec!["华南".into(), "280".into()],
                    vec!["华北".into(), "50".into()],
                ],
            }],
            column_types: vec!["text".into(), "number".into()],
            cells: Vec::new(),
            warnings: Vec::new(),
        };
        let sheet_doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Sheet,
            "源表",
            &serde_json::to_string(&wb).unwrap(),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let chart_json = r#"{"schemaVersion":1,"kind":"bar","title":"销售","categories":["x"],"series":[{"name":"S","values":[1]}]}"#;
        let chart_doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Chart,
            "图表",
            chart_json,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Binding a chart to itself is rejected.
        assert!(chart_bind_dataset_inner(
            &conn,
            &dir,
            chart_doc.id.clone(),
            Some(chart_doc.id.clone()),
            sheet_doc.version_id.clone(),
            "A1:B3".into(),
            "hash".into(),
            json!({"x": "col0", "y": "col1"}),
        )
        .is_err());

        let binding = chart_bind_dataset_inner(
            &conn,
            &dir,
            chart_doc.id.clone(),
            Some(sheet_doc.id.clone()),
            sheet_doc.version_id.clone(),
            "A1:B3".into(),
            "hash".into(),
            json!({"x": "col0", "y": "col1"}),
        )
        .unwrap();
        assert!(!binding.stale);
        let chart_now = repo::artifact::read(&conn, &dir, &chart_doc.id, None).unwrap();
        assert!(chart_now.content.contains(&binding.id));
        crate::artifact_spec::validate_chart_json(&chart_now.content).unwrap();

        // Range A1:B3 excludes the 4th row (华北) during recompute.
        let recomputed = chart_recompute_binding_inner(&conn, &dir, &binding.id).unwrap();
        assert_eq!(recomputed.dataset_version, sheet_doc.version_id);
        assert_eq!(recomputed.series_map["categories"], json!(["华东", "华南"]));
        assert_eq!(
            recomputed.series_map["series"][0]["values"],
            json!([120.0, 280.0])
        );
        assert_eq!(
            recomputed.series_map["series"][0]["name"],
            json!("销售额")
        );

        // Editing the dataset creates a new version and marks the chart binding stale.
        let mut wb2 = wb.clone();
        wb2.sheets[0].cells[1][1] = "520".into();
        let sheet_v2 = sheet_update_cells_inner(
            &conn,
            &dir,
            &conv.id,
            &sheet_doc.id,
            &sheet_doc.version_id,
            &wb2,
        )
        .unwrap();
        let stale_binding = read_chart_binding(&conn, &binding.id).unwrap();
        assert!(stale_binding.stale, "source edit must mark bound charts stale");

        // Recompute picks up the latest dataset version and updates both binding and chart content.
        let recomputed2 = chart_recompute_binding_inner(&conn, &dir, &binding.id).unwrap();
        assert_eq!(recomputed2.dataset_version, sheet_v2.version_id);
        assert!(!recomputed2.stale);
        assert_eq!(
            recomputed2.series_map["series"][0]["values"],
            json!([520.0, 280.0])
        );
        let chart_after = repo::artifact::read(&conn, &dir, &chart_doc.id, None).unwrap();
        assert!(chart_after.content.contains("520"));
        crate::artifact_spec::validate_chart_json(&chart_after.content).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod q02r4_07 {
    use super::*;

    fn initial_chart(kind: &str) -> String {
        match kind {
            "line" | "area" | "bar" | "stackedBar" => {
                format!(r#"{{"schemaVersion":1,"kind":"{kind}","categories":["x"],"series":[{{"name":"S","values":[1]}}]}}"#)
            }
            "pie" | "donut" => {
                format!(r#"{{"schemaVersion":1,"kind":"{kind}","data":[{{"name":"x","value":1}}]}}"#)
            }
            "scatter" => r#"{"schemaVersion":1,"kind":"scatter","series":[{"name":"S","points":[[0,0]]}]}"#.to_owned(),
            "radar" => r#"{"schemaVersion":1,"kind":"radar","indicators":[{"name":"a","max":1},{"name":"b","max":1},{"name":"c","max":1}],"series":[{"name":"S","values":[1,1,1]}]}"#.to_owned(),
            "heatmap" => r#"{"schemaVersion":1,"kind":"heatmap","xCategories":["x"],"yCategories":["y"],"values":[[0,0,1]]}"#.to_owned(),
            other => panic!("unexpected chart kind {other}"),
        }
    }

    fn workbook_from_cells(cells: Vec<Vec<String>>) -> SheetWorkbookSpec {
        SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "销售".into(),
                column_types: vec!["text".into(), "number".into()],
                cells,
            }],
            column_types: vec!["text".into(), "number".into()],
            cells: Vec::new(),
            warnings: Vec::new(),
        }
    }

    #[allow(clippy::type_complexity)]
    fn setup_bound_chart(
        kind: &str,
        cells: Vec<Vec<String>>,
        range: &str,
        series_map: Value,
    ) -> (
        rusqlite::Connection,
        std::path::PathBuf,
        String,
        ArtifactDocument,
        ArtifactDocument,
        ChartDataBinding,
    ) {
        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-q02r4-e04-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "E04 fix").unwrap();
        let wb = workbook_from_cells(cells);
        let sheet = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Sheet,
            "源表",
            &serde_json::to_string(&wb).unwrap(),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let chart = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Chart,
            "图表",
            &initial_chart(kind),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let binding = chart_bind_dataset_inner(
            &conn,
            &dir,
            chart.id.clone(),
            Some(sheet.id.clone()),
            sheet.version_id.clone(),
            range.into(),
            "hash".into(),
            series_map,
        )
        .unwrap();
        (conn, dir, conv.id, sheet, chart, binding)
    }

    #[test]
    fn explicit_missing_sheet_range_errors_instead_of_falling_back_to_first_sheet() {
        let wb = workbook_from_cells(vec![
            vec!["区域".into(), "销售额".into()],
            vec!["华东".into(), "120".into()],
        ]);
        let err = slice_workbook_by_range(&wb, "不存在的表!A1:B2", None).unwrap_err();
        assert!(err.message.contains("未找到工作表"), "unexpected error: {}", err.message);
        let err = slice_workbook_by_range(&wb, "A1:B2", Some("不存在的表")).unwrap_err();
        assert!(err.message.contains("未找到工作表"), "unexpected error: {}", err.message);
        let ok = slice_workbook_by_range(&wb, "销售!A1:B2", None).unwrap();
        assert_eq!(ok.sheets[0].name, "销售");
        assert_eq!(ok.sheets[0].cells.len(), 2);
    }

    #[test]
    fn recompute_with_explicit_missing_sheet_range_errors() {
        let cells = vec![
            vec!["区域".into(), "销售额".into()],
            vec!["华东".into(), "120".into()],
            vec!["华南".into(), "280".into()],
        ];
        let (conn, dir, _conv_id, _sheet, _chart, binding) = setup_bound_chart(
            "bar",
            cells,
            "不存在的表!A1:B3",
            json!({"x": "col0", "y": "col1"}),
        );
        let err = chart_recompute_binding_inner(&conn, &dir, &binding.id).unwrap_err();
        assert!(err.message.contains("未找到工作表"), "unexpected error: {}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sheet_update_cells_rolls_back_version_when_stale_marking_fails() {
        let cells = vec![
            vec!["区域".into(), "销售额".into()],
            vec!["华东".into(), "120".into()],
            vec!["华南".into(), "280".into()],
        ];
        let (conn, dir, conv_id, sheet, _chart, binding) = setup_bound_chart(
            "bar",
            cells.clone(),
            "A1:B3",
            json!({"x": "col0", "y": "col1"}),
        );
        conn.execute(
            "CREATE TRIGGER block_stale_update BEFORE UPDATE ON chart_data_bindings
             BEGIN SELECT RAISE(ABORT, 'blocked stale update'); END",
            [],
        )
        .unwrap();
        let mut wb = workbook_from_cells(cells);
        wb.sheets[0].cells[1][1] = "999".into();
        let before = repo::artifact::read(&conn, &dir, &sheet.id, None).unwrap();
        let err = sheet_update_cells_inner(
            &conn,
            &dir,
            &conv_id,
            &sheet.id,
            &before.version_id,
            &wb,
        )
        .unwrap_err();
        assert!(err.message.contains("blocked stale update"));
        let after = repo::artifact::read(&conn, &dir, &sheet.id, None).unwrap();
        assert_eq!(after.version_id, before.version_id, "sheet version must roll back");
        assert_eq!(repo::artifact::history(&conn, &sheet.id).unwrap().len(), 1);
        assert!(!read_chart_binding(&conn, &binding.id).unwrap().stale);

        conn.execute("DROP TRIGGER block_stale_update", []).unwrap();
        let updated = sheet_update_cells_inner(
            &conn,
            &dir,
            &conv_id,
            &sheet.id,
            &before.version_id,
            &wb,
        )
        .unwrap();
        assert_ne!(updated.version_id, before.version_id);
        assert!(read_chart_binding(&conn, &binding.id).unwrap().stale);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recompute_error_rolls_back_and_preserves_stale() {
        let cells = vec![
            vec!["区域".into(), "销售额".into()],
            vec!["华东".into(), "120".into()],
            vec!["华南".into(), "280".into()],
        ];
        let (conn, dir, conv_id, sheet, chart, binding) = setup_bound_chart(
            "pie",
            cells.clone(),
            "A1:B3",
            json!({"x": "col0", "y": "col1"}),
        );
        let chart_after_bind = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
        let chart_history_before = repo::artifact::history(&conn, &chart.id).unwrap().len();
        let mut wb = workbook_from_cells(cells);
        wb.sheets[0].cells[1][1] = "-5".into();
        let sheet_v2 = sheet_update_cells_inner(
            &conn,
            &dir,
            &conv_id,
            &sheet.id,
            &sheet.version_id,
            &wb,
        )
        .unwrap();
        let stale = read_chart_binding(&conn, &binding.id).unwrap();
        assert!(stale.stale);
        assert_eq!(stale.dataset_version, sheet.version_id);
        let before_series = stale.series_map.clone();

        let err = chart_recompute_binding_inner(&conn, &dir, &binding.id).unwrap_err();
        assert!(err.message.contains("负数"), "unexpected error: {}", err.message);
        let after = read_chart_binding(&conn, &binding.id).unwrap();
        assert!(after.stale, "failed recompute must preserve stale=1");
        assert_eq!(after.dataset_version, sheet.version_id);
        assert_eq!(after.series_map, before_series);
        let chart_still = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
        assert_eq!(chart_still.version_id, chart_after_bind.version_id);
        assert_eq!(
            repo::artifact::history(&conn, &chart.id).unwrap().len(),
            chart_history_before,
            "failed recompute must not create a chart version"
        );

        let mut wb2 = wb.clone();
        wb2.sheets[0].cells[1][1] = "15".into();
        let sheet_v3 = sheet_update_cells_inner(
            &conn,
            &dir,
            &conv_id,
            &sheet.id,
            &sheet_v2.version_id,
            &wb2,
        )
        .unwrap();
        let ok = chart_recompute_binding_inner(&conn, &dir, &binding.id).unwrap();
        assert!(!ok.stale);
        assert_eq!(ok.dataset_version, sheet_v3.version_id);
        assert_eq!(ok.series_map["data"][0]["value"].as_f64(), Some(15.0));
        assert_eq!(ok.series_map["data"][1]["value"].as_f64(), Some(280.0));
        let chart_final = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
        crate::artifact_spec::validate_chart_json(&chart_final.content).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recompute_supports_all_valid_chart_kinds() {
        let cells = vec![
            vec!["指标".into(), "数值".into()],
            vec!["1".into(), "10".into()],
            vec!["2".into(), "20".into()],
            vec!["3".into(), "30".into()],
        ];
        for kind in [
            "line",
            "area",
            "bar",
            "stackedBar",
            "pie",
            "donut",
            "scatter",
            "radar",
            "heatmap",
        ] {
            let (conn, dir, _conv_id, sheet, chart, binding) = setup_bound_chart(
                kind,
                cells.clone(),
                "A1:B4",
                json!({"x": "col0", "y": "col1"}),
            );
            let recomputed = chart_recompute_binding_inner(&conn, &dir, &binding.id).unwrap();
            assert!(!recomputed.stale, "kind {kind} should clear stale");
            assert_eq!(recomputed.dataset_version, sheet.version_id, "kind {kind}");
            let chart_doc = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
            crate::artifact_spec::validate_chart_json(&chart_doc.content)
                .unwrap_or_else(|e| panic!("kind {kind} produced invalid chart: {}", e.message));
            let chart_val: Value = serde_json::from_str(&chart_doc.content).unwrap();
            match kind {
                "line" | "area" | "bar" | "stackedBar" => {
                    assert_eq!(chart_val["categories"], json!(["1", "2", "3"]), "kind {kind}");
                    assert_eq!(
                        chart_val["series"][0]["values"],
                        json!([10.0, 20.0, 30.0]),
                        "kind {kind}"
                    );
                }
                "pie" | "donut" => {
                    assert_eq!(
                        chart_val["data"],
                        json!([
                            {"name": "1", "value": 10.0},
                            {"name": "2", "value": 20.0},
                            {"name": "3", "value": 30.0}
                        ]),
                        "kind {kind}"
                    );
                }
                "scatter" => {
                    assert_eq!(
                        chart_val["series"][0]["points"],
                        json!([[1.0, 10.0], [2.0, 20.0], [3.0, 30.0]]),
                        "kind {kind}"
                    );
                }
                "radar" => {
                    assert_eq!(
                        chart_val["indicators"],
                        json!([
                            {"name": "1", "max": 30.0},
                            {"name": "2", "max": 30.0},
                            {"name": "3", "max": 30.0}
                        ]),
                        "kind {kind}"
                    );
                    assert_eq!(
                        chart_val["series"][0]["values"],
                        json!([10.0, 20.0, 30.0]),
                        "kind {kind}"
                    );
                }
                "heatmap" => {
                    assert_eq!(chart_val["xCategories"], json!(["1", "2", "3"]), "kind {kind}");
                    assert_eq!(chart_val["yCategories"], json!(["数值"]), "kind {kind}");
                    assert_eq!(
                        chart_val["values"],
                        json!([[0, 0, 10.0], [1, 0, 20.0], [2, 0, 30.0]]),
                        "kind {kind}"
                    );
                }
                other => panic!("unexpected kind {other}"),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::{
        ArtifactType, ErrorKind, InMemoryCredentialStore, SheetFilterRule, SheetPivotSpec,
    };
    use crate::repo;
    use serde_json::json;
    use std::sync::Arc;

    fn test_state() -> (AppState, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("musecanvas-sheet-cov-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.data_dir = dir.clone();
        (state, dir)
    }

    /// Construct a Tauri `State` wrapper around a test `AppState`. `State<'r, T>` is a
    /// single-reference newtype; this lets unit tests exercise the command entry points
    /// without a full Tauri runtime.
    fn state_ref(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    fn workbook(cells: Vec<Vec<String>>) -> SheetWorkbookSpec {
        SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "销售".into(),
                column_types: vec!["text".into(), "number".into()],
                cells: cells.clone(),
            }],
            column_types: vec!["text".into(), "number".into()],
            cells,
            warnings: Vec::new(),
        }
    }

    fn base_cells() -> Vec<Vec<String>> {
        vec![
            vec!["区域".into(), "产品".into(), "销售额".into(), "备注".into()],
            vec!["华东".into(), "A".into(), "120".into(), "正常".into()],
            vec!["华东".into(), "B".into(), "80".into(), "".into()],
            vec!["华南".into(), "A".into(), "200".into(), "=CMD".into()],
            vec!["华南".into(), "B".into(), "50".into(), "正常".into()],
        ]
    }

    #[test]
    fn query_sheet_workbook_filters_pivots_and_errors() {
        let wb = workbook(base_cells());
        let base = |filters: Vec<SheetFilterRule>, pivot: Option<SheetPivotSpec>| {
            query_sheet_workbook(
                &wb,
                &SheetQueryInput {
                    sheet_name: None,
                    filters,
                    pivot,
                },
            )
        };

        let eq = base(
            vec![SheetFilterRule {
                column: 0,
                op: "eq".into(),
                value: "华东".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(eq.filtered_rows.len(), 2);

        let neq = base(
            vec![SheetFilterRule {
                column: 1,
                op: "neq".into(),
                value: "A".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(neq.filtered_rows.len(), 2);

        let contains = base(
            vec![SheetFilterRule {
                column: 3,
                op: "contains".into(),
                value: "正常".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(contains.filtered_rows.len(), 2);

        let gt = base(
            vec![SheetFilterRule {
                column: 2,
                op: "gt".into(),
                value: "100".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(gt.filtered_rows.len(), 2);

        let gte = base(
            vec![SheetFilterRule {
                column: 2,
                op: "gte".into(),
                value: "120".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(gte.filtered_rows.len(), 2);

        // Non-numeric comparison fails the filter; unknown operator passes; missing column is "".
        let gt_non_numeric = base(
            vec![SheetFilterRule {
                column: 0,
                op: "gt".into(),
                value: "1".into(),
            }],
            None,
        )
        .unwrap();
        assert!(gt_non_numeric.filtered_rows.is_empty());
        let gte_bad_value = base(
            vec![SheetFilterRule {
                column: 2,
                op: "gte".into(),
                value: "abc".into(),
            }],
            None,
        )
        .unwrap();
        assert!(gte_bad_value.filtered_rows.is_empty());
        let unknown = base(
            vec![SheetFilterRule {
                column: 99,
                op: "weird".into(),
                value: "x".into(),
            }],
            None,
        )
        .unwrap();
        assert_eq!(unknown.filtered_rows.len(), 4);

        let avg = base(
            vec![],
            Some(SheetPivotSpec {
                group_by: 0,
                value_column: 2,
                agg: "avg".into(),
            }),
        )
        .unwrap();
        assert_eq!(avg.pivot_rows.len(), 2);
        let east = avg.pivot_rows.iter().find(|r| r.group_key == "华东").unwrap();
        assert_eq!(east.value, 100.0);
        assert_eq!(east.count, 2);

        let count = base(
            vec![],
            Some(SheetPivotSpec {
                group_by: 0,
                value_column: 2,
                agg: "count".into(),
            }),
        )
        .unwrap();
        assert_eq!(count.pivot_rows.iter().map(|r| r.value).sum::<f64>(), 4.0);

        let sum = base(
            vec![],
            Some(SheetPivotSpec {
                group_by: 0,
                value_column: 2,
                agg: "sum".into(),
            }),
        )
        .unwrap();
        assert_eq!(sum.total, 450.0);

        // Missing group/value column falls back to "(空)" and 0.0; blank value cell parses as 0.
        let sparse = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "Sparse".into(),
                column_types: vec![],
                cells: vec![vec!["a".into()], vec!["x".into()], vec!["x".into(), "notnum".into()]],
            }],
            column_types: vec![],
            cells: vec![],
            warnings: vec![],
        };
        let sparse_res = query_sheet_workbook(
            &sparse,
            &SheetQueryInput {
                sheet_name: Some("Sparse".into()),
                filters: vec![],
                pivot: Some(SheetPivotSpec {
                    group_by: 5,
                    value_column: 5,
                    agg: "sum".into(),
                }),
            },
        )
        .unwrap();
        assert_eq!(sparse_res.pivot_rows.len(), 1);
        assert_eq!(sparse_res.pivot_rows[0].group_key, "(空)");
        assert_eq!(sparse_res.pivot_rows[0].value, 0.0);
        assert_eq!(sparse_res.total, 0.0);

        let missing_sheet = query_sheet_workbook(
            &wb,
            &SheetQueryInput {
                sheet_name: Some("不存在".into()),
                filters: vec![],
                pivot: None,
            },
        )
        .unwrap_err();
        assert_eq!(missing_sheet.kind, ErrorKind::NotFound);

        let empty_wb = SheetWorkbookSpec {
            sheets: vec![],
            column_types: vec![],
            cells: vec![],
            warnings: vec![],
        };
        let empty_err = query_sheet_workbook(
            &empty_wb,
            &SheetQueryInput {
                sheet_name: None,
                filters: vec![],
                pivot: None,
            },
        )
        .unwrap_err();
        assert_eq!(empty_err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn encode_csv_rows_quotes_escapes_and_neutralizes_formulas() {
        let rows = vec![
            vec!["plain".into(), "a,b".into(), "say \"hi\"".into()],
            vec!["line\nbreak".into(), "=SUM(A1)".into(), "-12.5".into()],
            vec!["@cmd".into(), "+1".into(), "-1+2".into()],
        ];
        let csv = encode_csv_rows(&rows);
        assert_eq!(
            csv,
            "plain,\"a,b\",\"say \"\"hi\"\"\"\n\"line\nbreak\",'=SUM(A1),-12.5\n'@cmd,'+1,'-1+2\n"
        );
        assert_eq!(encode_csv_rows(&[]), "");
    }

    #[test]
    fn parse_sheet_input_supports_csv_json_and_rejects_bad_inputs() {
        let csv = "名称,数量\nA,10\nB,x\n";
        let wb = parse_sheet_input("CSV", csv).unwrap();
        assert_eq!(wb.sheets.len(), 1);
        assert_eq!(wb.sheets[0].name, "Sheet1");
        assert_eq!(wb.column_types, vec!["text", "text"]);

        let numeric = parse_sheet_input("csv", "名称,数量\nA,10\nB,20.5\n").unwrap();
        assert_eq!(numeric.column_types, vec!["text", "number"]);

        let json_input = serde_json::to_string(&workbook(base_cells())).unwrap();
        let parsed_json = parse_sheet_input("json", &json_input).unwrap();
        assert_eq!(parsed_json.sheets[0].name, "销售");
        assert!(parse_sheet_input("json", "{bad").unwrap_err().message.contains("JSON"));

        let bad_format = parse_sheet_input("ods", "").unwrap_err();
        assert_eq!(bad_format.kind, ErrorKind::Invalid);
        assert!(bad_format.message.contains("ods"));

        for bad_xlsx in ["", "C:\\tmp\\a.xlsx", "/tmp/a.xlsx", "../a.xlsx", "a:b"] {
            let err = parse_sheet_input("xlsx", bad_xlsx).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid, "input: {bad_xlsx}");
        }
        let bad_b64 = parse_sheet_input("xlsx", "!!!not-base64!!!").unwrap_err();
        assert!(bad_b64.message.contains("Base64"));

        // Valid empty-sheet XLSX through a data URI prefix.
        let empty_spec = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "空表".into(),
                column_types: vec![],
                cells: vec![],
            }],
            column_types: vec![],
            cells: vec![],
            warnings: vec![],
        };
        let entries = build_sheet_xlsx_entries(&empty_spec);
        let xlsx_path = std::env::temp_dir().join(format!("sheet-empty-{}.xlsx", repo::new_id()));
        crate::backup::archive::write_zip_archive_with_overwrite(
            &xlsx_path,
            &entries,
            crate::backup::archive::ArchiveLimits::default(),
            true,
        )
        .unwrap();
        let b64 = BASE64_STANDARD.encode(std::fs::read(&xlsx_path).unwrap());
        let data_uri = format!(
            "data:application/vnd.openxmlformats-officedocument.spreadsheetml.sheet;base64,{b64}"
        );
        let parsed_empty = parse_sheet_input("xlsx", &data_uri).unwrap();
        assert_eq!(parsed_empty.sheets.len(), 1);
        assert_eq!(parsed_empty.sheets[0].name, "空表");
        assert!(parsed_empty.sheets[0].cells.is_empty());
        let _ = std::fs::remove_file(&xlsx_path);

        // >20MB decoded payload is rejected before parsing.
        let huge = BASE64_STANDARD.encode(vec![0u8; 20 * 1024 * 1024 + 1]);
        let huge_err = parse_sheet_input("xlsx", &huge).unwrap_err();
        assert!(huge_err.message.contains("20MB"));
    }

    #[test]
    fn parse_sheet_range_and_column_helpers_cover_invalid_and_normalized_ranges() {
        assert_eq!(column_letters_to_index(""), None);
        assert_eq!(column_letters_to_index("A1"), None);
        assert_eq!(column_letters_to_index("a"), Some(0));
        assert_eq!(column_letters_to_index("AA"), Some(26));

        assert_eq!(parse_sheet_range("   "), None);
        assert_eq!(parse_sheet_range("A0:B2"), None);
        assert_eq!(parse_sheet_range("1A:B2"), None);
        assert_eq!(parse_sheet_range("A:B"), None);
        assert_eq!(
            parse_sheet_range("'My Sheet'!C3:A1"),
            Some((Some("My Sheet".into()), 0, 0, 2, 2))
        );
        assert_eq!(parse_sheet_range("B2"), Some((None, 1, 1, 1, 1)));
        assert_eq!(parse_sheet_range("A1:B2"), Some((None, 0, 0, 1, 1)));
    }

    #[test]
    fn slice_workbook_by_range_preserves_header_pads_cells_and_handles_empty() {
        let wb = workbook(base_cells());
        // Invalid range clones the workbook unchanged.
        let cloned = slice_workbook_by_range(&wb, "bad", None).unwrap();
        assert_eq!(cloned, wb);

        // Row range starting at row 2 preserves the header row, and pads short rows/columns.
        let sliced = slice_workbook_by_range(&wb, "A2:C3", None).unwrap();
        let cells = &sliced.sheets[0].cells;
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0], vec!["区域", "产品", "销售额"]);
        assert_eq!(cells[1], vec!["华东", "A", "120"]);
        assert_eq!(cells[2], vec!["华东", "B", "80"]);

        let narrow = SheetWorkbookSpec {
            sheets: vec![SheetTabSpec {
                name: "T".into(),
                column_types: vec![],
                cells: vec![
                    vec!["h".into(), "i".into(), "j".into()],
                    vec!["a".into()],
                    vec![],
                ],
            }],
            column_types: vec![],
            cells: vec![],
            warnings: vec![],
        };
        let padded = slice_workbook_by_range(&narrow, "A2:C3", Some("T")).unwrap();
        let cells = &padded.sheets[0].cells;
        assert_eq!(cells[0], vec!["h", "i", "j"]);
        assert_eq!(cells[1], vec!["a", "", ""]);
        assert_eq!(cells[2], vec!["", "", ""]);

        let empty = SheetWorkbookSpec {
            sheets: vec![],
            column_types: vec![],
            cells: vec![],
            warnings: vec![],
        };
        let err = slice_workbook_by_range(&empty, "A1:B2", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("没有任何工作表"));
    }

    #[tokio::test]
    async fn python_sheet_analysis_validates_script_and_document_and_reports_runtime_errors() {
        let dir = std::env::temp_dir().join(format!("musecanvas-sheet-py-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache_dir = std::env::temp_dir().join("musecanvas-test-cwasm-cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        crate::compute::set_cache_dir(cache_dir);

        let mut doc = ArtifactDocument {
            id: "sheet-cov".into(),
            conversation_id: "conv-cov".into(),
            r#type: ArtifactType::Sheet,
            title: "数据".into(),
            version_id: "v1".into(),
            version_number: 1,
            parent_version_id: None,
            source: "user".into(),
            message_id: None,
            language: None,
            content: serde_json::to_string(&workbook(base_cells())).unwrap(),
            sha256: "0".repeat(64),
            change_summary: None,
            reverted_from_version_id: None,
            created_at: 1,
        };
        let query = SheetQueryInput {
            sheet_name: None,
            filters: vec![],
            pivot: Some(SheetPivotSpec {
                group_by: 0,
                value_column: 2,
                agg: "sum".into(),
            }),
        };
        let empty_script = run_python_sheet_analysis_inner(&doc, "A1:D3", "   ", &query, None)
            .await
            .unwrap_err();
        assert!(empty_script.message.contains("不能为空"));

        let bad_doc = ArtifactDocument {
            content: "not json".into(),
            ..doc.clone()
        };
        let bad_content = run_python_sheet_analysis_inner(&bad_doc, "A1:B2", "print(1)", &query, None)
            .await
            .unwrap_err();
        assert!(bad_content.message.contains("源表格式无效"));

        if crate::compute::locate_runtime_paths().is_none() {
            return;
        }

        // RuntimeError with non-empty stderr from a Python exception.
        let runtime_err = run_python_sheet_analysis_inner(
            &doc,
            "A1:D3",
            "raise ValueError('boom')",
            &query,
            Some(5_000),
        )
        .await
        .unwrap_err();
        assert!(runtime_err.message.contains("Python 沙箱执行失败"));
        assert!(runtime_err.message.contains("boom"));

        // OutputLimit falls into the generic sandbox-unavailable branch.
        let huge_stdout = "print('x' * 70000)";
        let limit_err = run_python_sheet_analysis_inner(
            &doc,
            "A1:D3",
            huge_stdout,
            &query,
            Some(5_000),
        )
        .await
        .unwrap_err();
        assert!(limit_err.message.contains("隔离 Python 沙箱"));

        // Successful run covers structured result / range slicing.
        let ok = run_python_sheet_analysis_inner(
            &doc,
            "销售!A1:C3",
            "emit_result({'ok': True})",
            &query,
            Some(5_000),
        )
        .await
        .unwrap();
        assert_eq!(ok["isolated"], true);
        assert_eq!(ok["structuredResult"]["ok"], true);
        assert_eq!(ok["total"], 200.0);

        doc.content = "{}".into();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chart_bind_dataset_inner_validates_artifacts_range_and_series_map() {
        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-sheet-bind-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "bind").unwrap();
        let sheet = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Sheet,
            "源表",
            &serde_json::to_string(&workbook(base_cells())).unwrap(),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let chart = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Chart,
            "图表",
            r#"{"schemaVersion":1,"kind":"bar","categories":["x"],"series":[{"name":"S","values":[1]}]}"#,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let md = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "文档",
            "# hi",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        let call = |artifact_id: &str,
                    dataset: Option<String>,
                    version: &str,
                    range: &str,
                    series: Value| {
            chart_bind_dataset_inner(
                &conn,
                &dir,
                artifact_id.into(),
                dataset,
                version.into(),
                range.into(),
                "hash".into(),
                series,
            )
        };

        assert!(call(&md.id, Some(sheet.id.clone()), &sheet.version_id, "A1:B2", json!({}))
            .unwrap_err()
            .message
            .contains("仅图表作品"));
        assert!(call(&chart.id, None, &sheet.version_id, "A1:B2", json!({}))
            .unwrap_err()
            .message
            .contains("缺少数据源"));
        assert!(call(&chart.id, Some("  ".into()), &sheet.version_id, "A1:B2", json!({}))
            .unwrap_err()
            .message
            .contains("缺少数据源"));
        assert!(call(&chart.id, Some(md.id.clone()), &md.version_id, "A1:B2", json!({}))
            .unwrap_err()
            .message
            .contains("必须是表格作品"));
        assert!(call(&chart.id, Some(sheet.id.clone()), &sheet.version_id, "bad", json!({}))
            .unwrap_err()
            .message
            .contains("无效的数据范围"));
        assert!(call(&chart.id, Some(sheet.id.clone()), &sheet.version_id, "A1:B2", json!([]))
            .unwrap_err()
            .message
            .contains("seriesMap"));

        // Chart content that is valid JSON but not an object skips content update and still binds.
        let array_chart = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "数组图表",
            "[]",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute("UPDATE artifacts SET type = 'chart' WHERE id = ?1", [&array_chart.id])
            .unwrap();
        let bound = call(&array_chart.id, Some(sheet.id.clone()), &sheet.version_id, "A1:B2", json!({"x": "col0", "y": "col1"}))
            .unwrap();
        assert_eq!(bound.artifact_id, array_chart.id);

        // Invalid chart JSON is rejected.
        let bad_chart = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "坏图表",
            "not json",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute("UPDATE artifacts SET type = 'chart' WHERE id = ?1", [&bad_chart.id])
            .unwrap();
        assert!(call(&bad_chart.id, Some(sheet.id.clone()), &sheet.version_id, "A1:B2", json!({}))
            .unwrap_err()
            .message
            .contains("图表配置无效"));

        // Second binding supersedes the first one for the same chart.
        let second = call(&chart.id, Some(sheet.id.clone()), &sheet.version_id, "A1:B2", json!({"x": "col0", "y": "col1"}))
            .unwrap();
        let third = call(&chart.id, Some(sheet.id.clone()), &sheet.version_id, "A1:B2", json!({"x": "col0", "y": "col1"}))
            .unwrap();
        assert!(read_chart_binding(&conn, &second.id).unwrap().stale);
        assert!(!read_chart_binding(&conn, &third.id).unwrap().stale);

        assert_eq!(
            read_chart_binding(&conn, "missing-binding").unwrap_err().kind,
            ErrorKind::NotFound
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_recomputed_chart_payload_handles_resolution_errors_and_all_kinds() {
        let tab = SheetTabSpec {
            name: "S".into(),
            column_types: vec![],
            cells: vec![
                vec!["名称".into(), "数值".into(), "".into()],
                vec!["".into(), "1,234.5".into(), "".into()],
                vec!["".into(), "NaN".into(), "".into()],
                vec!["x".into(), "5".into(), "".into()],
            ],
        };

        // Explicit col prefix / numeric string / header name resolution and label fallback.
        let mut chart = json!({"schemaVersion": 1, "kind": "line"});
        let map = build_recomputed_chart_payload(
            &mut chart,
            &tab,
            &json!({"x": "名称", "y": "col1"}),
            "v1",
        )
        .unwrap();
        assert_eq!(map["x"], "名称");
        assert_eq!(map["y"], "col1");
        assert_eq!(chart["categories"], json!(["1", "2", "x"]));
        assert_eq!(chart["series"][0]["values"], json!([1234.5, 0.0, 5.0]));

        // Numeric y string and fallback y when x column is non-zero.
        let mut chart = json!({"schemaVersion": 1, "kind": "bar"});
        let map = build_recomputed_chart_payload(
            &mut chart,
            &tab,
            &json!({"x": "1", "y": "0"}),
            "v2",
        )
        .unwrap();
        assert_eq!(map["x"], "1");
        assert_eq!(chart["series"][0]["values"], json!([0.0, 0.0, 0.0]));

        // Missing series_map keys use default col0/col1 and header series name.
        let mut chart = json!({"schemaVersion": 1, "kind": "line"});
        let map = build_recomputed_chart_payload(&mut chart, &tab, &json!({}), "v3").unwrap();
        assert_eq!(map["x"], "col0");
        assert_eq!(map["y"], "col1");
        assert_eq!(chart["series"][0]["name"], "数值");

        // Unknown column name falls back to default; blank rows are skipped.
        let tab_blank = SheetTabSpec {
            name: "B".into(),
            column_types: vec![],
            cells: vec![
                vec!["".into(), "".into()],
                vec!["".into(), "".into()],
                vec!["row".into(), "7".into()],
            ],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "line"});
        let map = build_recomputed_chart_payload(
            &mut chart,
            &tab_blank,
            &json!({"x": "missing", "y": "missing2"}),
            "v4",
        )
        .unwrap();
        assert_eq!(map["y"], "missing2");
        assert_eq!(chart["categories"], json!(["row"]));
        assert_eq!(chart["series"][0]["values"], json!([7.0]));

        // Header has no y name and series map lacks y -> default "数值".
        let tab_empty_header = SheetTabSpec {
            name: "E".into(),
            column_types: vec![],
            cells: vec![vec![], vec!["a".into(), "1".into()]],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "line"});
        let map = build_recomputed_chart_payload(
            &mut chart,
            &tab_empty_header,
            &json!({}),
            "v5",
        )
        .unwrap();
        assert_eq!(map["y"], "col1");
        assert_eq!(chart["series"][0]["name"], "数值");

        // No data rows -> error.
        let only_header = SheetTabSpec {
            name: "H".into(),
            column_types: vec![],
            cells: vec![vec!["h".into()]],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "line"});
        assert!(build_recomputed_chart_payload(&mut chart, &only_header, &json!({}), "v")
            .unwrap_err()
            .message
            .contains("没有可重算的数据行"));

        // Missing kind -> error.
        let mut chart = json!({"schemaVersion": 1});
        assert!(build_recomputed_chart_payload(&mut chart, &tab, &json!({}), "v")
            .unwrap_err()
            .message
            .contains("缺少 kind"));

        // Unsupported kind -> error.
        let mut chart = json!({"schemaVersion": 1, "kind": "bogus"});
        assert!(build_recomputed_chart_payload(&mut chart, &tab, &json!({}), "v")
            .unwrap_err()
            .message
            .contains("不支持的图表类型"));

        // Radar requires >= 3 rows, non-negative values, and falls back max to 1 when all zero.
        let two_rows = SheetTabSpec {
            name: "R".into(),
            column_types: vec![],
            cells: vec![
                vec!["k".into(), "v".into()],
                vec!["a".into(), "1".into()],
                vec!["b".into(), "2".into()],
            ],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "radar"});
        assert!(build_recomputed_chart_payload(&mut chart, &two_rows, &json!({}), "v")
            .unwrap_err()
            .message
            .contains("至少需要 3 个"));

        let three_rows = SheetTabSpec {
            name: "R".into(),
            column_types: vec![],
            cells: vec![
                vec!["k".into(), "v".into()],
                vec!["a".into(), "1".into()],
                vec!["b".into(), "-2".into()],
                vec!["c".into(), "3".into()],
            ],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "radar"});
        assert!(build_recomputed_chart_payload(&mut chart, &three_rows, &json!({}), "v")
            .unwrap_err()
            .message
            .contains("不能为负数"));

        let zero_rows = SheetTabSpec {
            name: "R".into(),
            column_types: vec![],
            cells: vec![
                vec!["k".into(), "v".into()],
                vec!["a".into(), "0".into()],
                vec!["b".into(), "0".into()],
                vec!["c".into(), "0".into()],
            ],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "radar"});
        build_recomputed_chart_payload(&mut chart, &zero_rows, &json!({}), "v").unwrap();
        assert_eq!(chart["indicators"][0]["max"], 1.0);

        // Scatter with non-numeric x labels falls back to 1-based indexes.
        let scatter_tab = SheetTabSpec {
            name: "S".into(),
            column_types: vec![],
            cells: vec![
                vec!["x".into(), "y".into()],
                vec!["label".into(), "2".into()],
                vec!["3.5".into(), "4".into()],
            ],
        };
        let mut chart = json!({"schemaVersion": 1, "kind": "scatter"});
        build_recomputed_chart_payload(&mut chart, &scatter_tab, &json!({}), "v").unwrap();
        assert_eq!(chart["series"][0]["points"], json!([[1.0, 2.0], [3.5, 4.0]]));
    }

    #[test]
    fn chart_recompute_binding_inner_covers_all_validation_errors() {
        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-sheet-recompute-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "recompute").unwrap();
        let make = |kind: ArtifactType, title: &str, content: &str| {
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                kind,
                title,
                content,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let sheet = make(
            ArtifactType::Sheet,
            "sheet",
            &serde_json::to_string(&workbook(base_cells())).unwrap(),
        );
        let chart = make(
            ArtifactType::Chart,
            "chart",
            r#"{"schemaVersion":1,"kind":"bar","categories":["x"],"series":[{"name":"S","values":[1]}]}"#,
        );
        let md = make(ArtifactType::Markdown, "md", "# doc");

        let insert_binding = |id: &str,
                              artifact_id: &str,
                              dataset_id: Option<&str>,
                              range: &str| {
            conn.execute(
                "INSERT INTO chart_data_bindings
                 (id, artifact_id, dataset_artifact_id, dataset_version, range_spec, script_hash, series_map_json, stale, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'h', '{\"x\":\"col0\",\"y\":\"col1\"}', 1, 1)",
                params![id, artifact_id, dataset_id, "v1", range],
            )
            .unwrap();
        };

        assert_eq!(
            chart_recompute_binding_inner(&conn, &dir, "missing").unwrap_err().kind,
            ErrorKind::NotFound
        );

        insert_binding("b-null-dataset", &chart.id, None, "A1:B2");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-null-dataset")
            .unwrap_err()
            .message
            .contains("缺少数据源"));

        insert_binding("b-md-dataset", &chart.id, Some(&md.id), "A1:B2");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-md-dataset")
            .unwrap_err()
            .message
            .contains("必须是表格作品"));

        let bad_sheet = make(ArtifactType::Sheet, "bad sheet", "not json");
        insert_binding("b-bad-sheet", &chart.id, Some(&bad_sheet.id), "A1:B2");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-bad-sheet")
            .unwrap_err()
            .message
            .contains("源表格式无效"));

        let no_sheets = make(
            ArtifactType::Sheet,
            "empty sheets",
            r#"{"sheets":[],"columnTypes":[],"cells":[],"warnings":[]}"#,
        );
        insert_binding("b-no-sheets", &chart.id, Some(&no_sheets.id), "bad-range");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-no-sheets")
            .unwrap_err()
            .message
            .contains("源表没有工作表"));

        insert_binding("b-md-target", &md.id, Some(&sheet.id), "A1:B2");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-md-target")
            .unwrap_err()
            .message
            .contains("绑定目标不是图表作品"));

        let bad_chart = make(ArtifactType::Markdown, "bad chart", "not json");
        conn.execute("UPDATE artifacts SET type = 'chart' WHERE id = ?1", [&bad_chart.id])
            .unwrap();
        insert_binding("b-bad-chart", &bad_chart.id, Some(&sheet.id), "A1:B2");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-bad-chart")
            .unwrap_err()
            .message
            .contains("图表配置无效"));

        // Chart no longer references the binding id.
        insert_binding("b-unreferenced", &chart.id, Some(&sheet.id), "A1:B2");
        assert!(chart_recompute_binding_inner(&conn, &dir, "b-unreferenced")
            .unwrap_err()
            .message
            .contains("不再引用"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sheet_update_cells_inner_rejects_non_sheet_artifact() {
        let conn = repo::test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-sheet-upd-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = repo::conversation::create(&conn, "upd").unwrap();
        let md = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "doc",
            "# x",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let err = sheet_update_cells_inner(
            &conn,
            &dir,
            &conv.id,
            &md.id,
            &md.version_id,
            &workbook(base_cells()),
        )
        .unwrap_err();
        assert!(err.message.contains("仅支持编辑表格类型作品"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_wrappers_import_update_query_export_and_chart_bindings() {
        let (state, dir) = test_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "cmd").unwrap()
        };
        let csv = "区域,销售额\n华东,120\n华南,280\n";
        let imported = sheet_import_file(
            state_ref(&state),
            conv.id.clone(),
            "导入表".into(),
            "csv".into(),
            csv.into(),
        )
        .unwrap();
        assert_eq!(imported.title, "导入表");
        assert!(imported.r#type == ArtifactType::Sheet);

        let wb = parse_sheet_input("csv", csv).unwrap();
        let mut updated_wb = wb.clone();
        updated_wb.sheets[0].cells[1][1] = "999".into();
        let updated = sheet_update_cells(
            state_ref(&state),
            conv.id.clone(),
            imported.id.clone(),
            imported.version_id.clone(),
            updated_wb,
        )
        .unwrap();
        assert_ne!(updated.version_id, imported.version_id);

        let query = SheetQueryInput {
            sheet_name: Some("Sheet1".into()),
            filters: vec![SheetFilterRule {
                column: 0,
                op: "eq".into(),
                value: "华南".into(),
            }],
            pivot: Some(SheetPivotSpec {
                group_by: 0,
                value_column: 1,
                agg: "sum".into(),
            }),
        };
        let result = sheet_query_pivot(
            state_ref(&state),
            conv.id.clone(),
            imported.id.clone(),
            Some(updated.version_id.clone()),
            query.clone(),
        )
        .unwrap();
        assert_eq!(result.total, 280.0);

        // CSV export with multi-sheet warning.
        let multi_sheet = SheetWorkbookSpec {
            sheets: vec![
                SheetTabSpec {
                    name: "S1".into(),
                    column_types: vec![],
                    cells: vec![vec!["a,b".into(), "=1+1".into()]],
                },
                SheetTabSpec {
                    name: "S2".into(),
                    column_types: vec![],
                    cells: vec![vec!["c".into()]],
                },
            ],
            column_types: vec![],
            cells: vec![vec!["fallback".into()]],
            warnings: vec![],
        };
        let multi = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Sheet,
                "多表",
                &serde_json::to_string(&multi_sheet).unwrap(),
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let csv_path = dir.join("out.csv");
        let csv_res = sheet_export_file(
            state_ref(&state),
            conv.id.clone(),
            multi.id.clone(),
            csv_path.to_string_lossy().into_owned(),
            "CSV".into(),
            None,
        )
        .unwrap();
        assert_eq!(csv_res["format"], "csv");
        assert_eq!(csv_res["warnings"].as_array().unwrap().len(), 1);
        assert_eq!(
            std::fs::read_to_string(&csv_path).unwrap(),
            "\"a,b\",'=1+1\n"
        );
        // Existing file requires explicit overwrite.
        assert!(sheet_export_file(
            state_ref(&state),
            conv.id.clone(),
            multi.id.clone(),
            csv_path.to_string_lossy().into_owned(),
            "csv".into(),
            Some(false),
        )
        .is_err());
        assert!(sheet_export_file(
            state_ref(&state),
            conv.id.clone(),
            multi.id.clone(),
            csv_path.to_string_lossy().into_owned(),
            "csv".into(),
            Some(true),
        )
        .is_ok());

        // XLSX export.
        let xlsx_path = dir.join("out.xlsx");
        let xlsx_res = sheet_export_file(
            state_ref(&state),
            conv.id.clone(),
            imported.id.clone(),
            xlsx_path.to_string_lossy().into_owned(),
            "xlsx".into(),
            Some(false),
        )
        .unwrap();
        assert_eq!(xlsx_res["format"], "xlsx");
        assert!(xlsx_path.is_file());

        // Invalid stored sheet content surfaces as an error.
        let bad = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Sheet,
                "bad",
                "not json",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        assert!(sheet_query_pivot(
            state_ref(&state),
            conv.id.clone(),
            bad.id.clone(),
            None,
            query.clone(),
        )
        .unwrap_err()
        .message
        .contains("表格数据结构无效"));
        assert!(sheet_export_file(
            state_ref(&state),
            conv.id.clone(),
            bad.id,
            dir.join("bad.csv").to_string_lossy().into_owned(),
            "csv".into(),
            None,
        )
        .unwrap_err()
        .message
        .contains("表格数据结构无效"));

        // Sheet Python analysis wrapper short-circuits empty script.
        let py_err = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(sheet_run_python_analysis(
                state_ref(&state),
                conv.id.clone(),
                imported.id.clone(),
                "A1:B2".into(),
                "  ".into(),
                query,
            ))
            .unwrap_err();
        assert!(py_err.message.contains("不能为空"));

        // Chart binding command wrappers.
        let chart = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Chart,
                "chart",
                r#"{"schemaVersion":1,"kind":"bar","categories":["x"],"series":[{"name":"S","values":[1]}]}"#,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let binding = chart_bind_dataset(
            state_ref(&state),
            chart.id.clone(),
            Some(imported.id.clone()),
            updated.version_id.clone(),
            "A1:B2".into(),
            "hash".into(),
            json!({"x": "col0", "y": "col1"}),
        )
        .unwrap();
        assert_eq!(
            chart_data_binding_get(state_ref(&state), binding.id.clone())
                .unwrap()
                .id,
            binding.id
        );
        assert!(chart_data_binding_get(state_ref(&state), "missing".into()).is_err());
        let recomputed = chart_recompute_binding(
            state_ref(&state),
            binding.id.clone(),
            None,
            None,
        )
        .unwrap();
        assert!(!recomputed.stale);
        assert_eq!(recomputed.series_map["series"][0]["values"], json!([999.0]));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
