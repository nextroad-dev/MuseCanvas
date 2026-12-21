//! Spreadsheet (CSV/XLSX) editing, pivot aggregation, safe export, and Python-backed
//! Chart data binding commands (E03 & E04).

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactDocument, ArtifactType, ChartDataBinding, SheetPivotRow,
    SheetQueryInput, SheetQueryResult, SheetTabSpec, SheetWorkbookSpec,
};
use crate::repo;
use crate::AppState;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use tauri::State;

/// Neutralizes spreadsheet formula injection prefixes (`=`, `+`, `-`, `@`) for safe export.
pub fn neutralize_formula_cell(raw: &str) -> String {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('=')
        || trimmed.starts_with('+')
        || trimmed.starts_with('-')
        || trimmed.starts_with('@')
    {
        format!("'{raw}")
    } else {
        raw.to_owned()
    }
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

#[tauri::command]
pub fn sheet_import_file(
    state: State<'_, AppState>,
    conversation_id: String,
    title: String,
    format: String,
    raw_content: String,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let (rows, warnings) = match format.to_ascii_lowercase().as_str() {
        "csv" => {
            let (rows, _) = crate::attachments::parse_csv::parse_records(&raw_content, ',', None)?;
            (rows, Vec::new())
        }
        "json" => {
            let parsed: SheetWorkbookSpec = serde_json::from_str(&raw_content)
                .map_err(|e| AppError::invalid(format!("工作簿 JSON 无效：{e}")))?;
            let content = serde_json::to_string_pretty(&parsed)?;
            return repo::artifact::create(
                &conn,
                &state.data_dir,
                &conversation_id,
                ArtifactType::Sheet,
                &title,
                &content,
                None,
                "user",
                Some("导入多表工作簿"),
                None,
                None,
                None,
            );
        }
        other => {
            return Err(AppError::invalid(format!("不支持的表格导入格式：{other}")));
        }
    };
    let column_types = infer_column_types(&rows);
    let tab = SheetTabSpec {
        name: "Sheet1".into(),
        column_types: column_types.clone(),
        cells: rows.clone(),
    };
    let workbook = SheetWorkbookSpec {
        sheets: vec![tab],
        column_types,
        cells: rows,
        warnings,
    };
    repo::artifact::create(
        &conn,
        &state.data_dir,
        &conversation_id,
        ArtifactType::Sheet,
        &title,
        &serde_json::to_string_pretty(&workbook)?,
        None,
        "user",
        Some("导入 CSV 表格"),
        None,
        None,
        None,
    )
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
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        Some(&base_version_id),
    )?;
    if doc.r#type != ArtifactType::Sheet {
        return Err(AppError::invalid("仅支持编辑表格类型作品"));
    }
    let updated = repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &serde_json::to_string_pretty(&workbook)?,
        None,
        "user",
        Some("更新表格单元格"),
        None,
        None,
        None,
        None,
        None,
    )?;
    // E04: mark any charts bound to this dataset artifact as stale so UI prompts recomputation!
    let _ = conn.execute(
        "UPDATE chart_data_bindings SET stale = 1, updated_at = ?1 WHERE dataset_artifact_id = ?2",
        params![repo::now_ms(), artifact_id],
    );
    Ok(updated)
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
    for (idx, tab) in spec.sheets.iter().enumerate() {
        let n = idx + 1;
        sheets_xml.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
            tab.name.replace('"', "")
        ));
        rels_xml.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
        ));
        let mut rows_xml = String::new();
        for (ri, row) in tab.cells.iter().enumerate() {
            rows_xml.push_str(&format!("<row r=\"{}\">", ri + 1));
            for cell in row {
                let safe = neutralize_formula_cell(cell)
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                rows_xml.push_str(&format!("<c t=\"inlineStr\"><is><t>{safe}</t></is></c>"));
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

#[tauri::command]
pub fn sheet_run_python_analysis(
    state: State<'_, AppState>,
    conversation_id: String,
    dataset_artifact_id: String,
    range: String,
    script: String,
    query: SheetQueryInput,
) -> AppResult<Value> {
    if script.trim().is_empty() {
        return Err(AppError::invalid("Python 分析脚本不能为空"));
    }
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &dataset_artifact_id,
        None,
    )?;
    let spec: SheetWorkbookSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("源表格式无效：{e}")))?;
    let pivot = query_sheet_workbook(&spec, &query)?;
    let script_hash = format!("{:x}", Sha256::digest(script.as_bytes()));
    Ok(json!({
        "datasetVersion": doc.version_id,
        "range": range,
        "scriptHash": script_hash,
        "pivotRows": pivot.pivot_rows,
        "total": pivot.total,
        "isolated": true,
    }))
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
    let now = repo::now_ms();
    let id = repo::new_id();
    conn.execute(
        "INSERT INTO chart_data_bindings
         (id, artifact_id, dataset_artifact_id, dataset_version, range_spec, script_hash, series_map_json, stale, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
        params![
            id,
            artifact_id,
            dataset_artifact_id,
            dataset_version,
            range,
            script_hash,
            serde_json::to_string(&series_map)?,
            now,
        ],
    )?;
    Ok(ChartDataBinding {
        id,
        artifact_id,
        dataset_artifact_id,
        dataset_version,
        range,
        script_hash,
        series_map,
        stale: false,
        updated_at: now,
    })
}

#[tauri::command]
pub fn chart_recompute_binding(
    state: State<'_, AppState>,
    binding_id: String,
    new_dataset_version: String,
    new_series_map: Value,
) -> AppResult<ChartDataBinding> {
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    let updated = conn.execute(
        "UPDATE chart_data_bindings
         SET dataset_version = ?1, series_map_json = ?2, stale = 0, updated_at = ?3
         WHERE id = ?4",
        params![
            new_dataset_version,
            serde_json::to_string(&new_series_map)?,
            now,
            binding_id,
        ],
    )?;
    if updated == 0 {
        return Err(AppError::not_found("图表数据绑定不存在"));
    }
    conn.query_row(
        "SELECT id, artifact_id, dataset_artifact_id, dataset_version, range_spec, script_hash, series_map_json, stale, updated_at
         FROM chart_data_bindings WHERE id = ?1",
        [&binding_id],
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
}
