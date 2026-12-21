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
    repo::artifact::create(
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
    let pivot = query_sheet_workbook(&spec, query)?;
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
}
