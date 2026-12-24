//! Local reusable templates with strict typed placeholder substitution (no expression evaluation)
//! and portable JSON import/export with collision renaming (B05).

use super::{expect_affected, new_id, non_empty, now_ms};
use crate::contract::{
    AppError, AppResult, LocalTemplate, TemplateParamDef, TemplateRenderResult,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;

fn escape_for_target(artifact_type: &str, value: &str) -> String {
    match artifact_type {
        "html" | "svg" => value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;"),
        "chart" | "composition" | "slides" | "sheet" => {
            let quoted = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
            quoted
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or("")
                .to_owned()
        }
        _ => value.to_owned(),
    }
}

fn validate_placeholder_syntax(content: &str) -> AppResult<()> {
    let mut cursor = 0usize;
    while let Some(rel) = content[cursor..].find("{{") {
        let start = cursor + rel + 2;
        let Some(end_rel) = content[start..].find("}}") else {
            return Err(AppError::invalid("模板占位符未闭合"));
        };
        let key = content[start..start + end_rel].trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(AppError::invalid(format!(
                "模板占位符「{key}」不合法：禁止表达式执行，仅允许字母、数字、下划线与连字符"
            )));
        }
        cursor = start + end_rel + 2;
    }
    Ok(())
}

pub fn list(conn: &Connection) -> AppResult<Vec<LocalTemplate>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, schema_version, artifact_type, content, params_json, defaults_json, asset_hashes_json, created_at, updated_at
         FROM local_templates
         ORDER BY updated_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        let params_raw: String = r.get(5)?;
        let defaults_raw: String = r.get(6)?;
        let hashes_raw: String = r.get(7)?;
        Ok(LocalTemplate {
            id: r.get(0)?,
            name: r.get(1)?,
            schema_version: r.get::<_, i64>(2)?.max(1) as u32,
            artifact_type: r.get(3)?,
            content: r.get(4)?,
            params: serde_json::from_str(&params_raw).unwrap_or_default(),
            defaults: serde_json::from_str(&defaults_raw).unwrap_or_default(),
            asset_hashes: serde_json::from_str(&hashes_raw).unwrap_or_default(),
            created_at: r.get(8)?,
            updated_at: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<LocalTemplate> {
    conn.query_row(
        "SELECT id, name, schema_version, artifact_type, content, params_json, defaults_json, asset_hashes_json, created_at, updated_at
         FROM local_templates WHERE id = ?1",
        [id],
        |r| {
            let params_raw: String = r.get(5)?;
            let defaults_raw: String = r.get(6)?;
            let hashes_raw: String = r.get(7)?;
            Ok(LocalTemplate {
                id: r.get(0)?,
                name: r.get(1)?,
                schema_version: r.get::<_, i64>(2)?.max(1) as u32,
                artifact_type: r.get(3)?,
                content: r.get(4)?,
                params: serde_json::from_str(&params_raw).unwrap_or_default(),
                defaults: serde_json::from_str(&defaults_raw).unwrap_or_default(),
                asset_hashes: serde_json::from_str(&hashes_raw).unwrap_or_default(),
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| AppError::not_found(format!("template {id} not found")))
}

#[allow(clippy::too_many_arguments)]
pub fn save(
    conn: &Connection,
    id: Option<&str>,
    name: &str,
    artifact_type: &str,
    content: &str,
    params_def: &[TemplateParamDef],
    defaults: &BTreeMap<String, String>,
    asset_hashes: &[String],
) -> AppResult<LocalTemplate> {
    let clean_name = non_empty(name, "name")?;
    let clean_type = non_empty(artifact_type, "artifactType")?;
    validate_placeholder_syntax(content)?;
    let now = now_ms();
    let tpl_id = id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(new_id);
    let params_json = serde_json::to_string(params_def)?;
    let defaults_json = serde_json::to_string(defaults)?;
    let hashes_json = serde_json::to_string(asset_hashes)?;
    conn.execute(
        "INSERT INTO local_templates
         (id, name, schema_version, artifact_type, content, params_json, defaults_json, asset_hashes_json, created_at, updated_at)
         VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            artifact_type = excluded.artifact_type,
            content = excluded.content,
            params_json = excluded.params_json,
            defaults_json = excluded.defaults_json,
            asset_hashes_json = excluded.asset_hashes_json,
            updated_at = excluded.updated_at",
        params![
            tpl_id,
            clean_name,
            clean_type,
            content,
            params_json,
            defaults_json,
            hashes_json,
            now
        ],
    )?;
    get(conn, &tpl_id)
}

pub fn render(
    conn: &Connection,
    id: &str,
    values: &BTreeMap<String, String>,
) -> AppResult<TemplateRenderResult> {
    let tpl = get(conn, id)?;
    validate_placeholder_syntax(&tpl.content)?;
    let mut resolved = BTreeMap::new();
    for param in &tpl.params {
        let val = values
            .get(&param.key)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| tpl.defaults.get(&param.key).filter(|s| !s.trim().is_empty()))
            .or_else(|| param.default_value.as_ref().filter(|s| !s.trim().is_empty()));
        match val {
            Some(v) => {
                if param.kind == "color"
                    && (!v.starts_with('#') || !(v.len() == 4 || v.len() == 7) || !v[1..].chars().all(|c| c.is_ascii_hexdigit()))
                {
                    return Err(AppError::invalid(format!("颜色参数「{}」格式无效", param.key)));
                }
                resolved.insert(param.key.clone(), escape_for_target(&tpl.artifact_type, v));
            }
            None if param.required => {
                return Err(AppError::invalid(format!("缺少必填模板参数：{}", param.key)));
            }
            None => {
                resolved.insert(param.key.clone(), String::new());
            }
        }
    }
    let mut rendered = String::with_capacity(tpl.content.len());
    let mut cursor = 0usize;
    while let Some(rel) = tpl.content[cursor..].find("{{") {
        let start = cursor + rel;
        let key_start = start + 2;
        let Some(end_rel) = tpl.content[key_start..].find("}}") else {
            return Err(AppError::invalid("模板占位符未闭合"));
        };
        let key_end = key_start + end_rel;
        let key = tpl.content[key_start..key_end].trim();
        rendered.push_str(&tpl.content[cursor..start]);
        let value = resolved
            .get(key)
            .ok_or_else(|| AppError::invalid(format!("未知模板参数：{key}")))?;
        rendered.push_str(value);
        cursor = key_end + 2;
    }
    rendered.push_str(&tpl.content[cursor..]);
    Ok(TemplateRenderResult {
        content: rendered,
        artifact_type: tpl.artifact_type,
        escaped_params: resolved,
    })
}

pub fn export_json(conn: &Connection, id: &str) -> AppResult<String> {
    let tpl = get(conn, id)?;
    Ok(serde_json::to_string_pretty(&tpl)?)
}

pub fn import_json(conn: &Connection, raw_json: &str) -> AppResult<LocalTemplate> {
    let parsed: LocalTemplate = serde_json::from_str(raw_json)
        .map_err(|e| AppError::invalid(format!("模板导入 JSON 无效：{e}")))?;
    validate_placeholder_syntax(&parsed.content)?;
    let existing_names: Vec<String> = list(conn)?.into_iter().map(|t| t.name).collect();
    let base_name = parsed.name.trim().to_owned();
    let mut final_name = base_name.clone();
    let mut copy_index = 1usize;
    while existing_names
        .iter()
        .any(|n| n.eq_ignore_ascii_case(&final_name))
    {
        copy_index += 1;
        final_name = if copy_index == 2 {
            format!("{base_name} (导入副本)")
        } else {
            format!("{base_name} (导入副本 {copy_index})")
        };
    }
    save(
        conn,
        None,
        &final_name,
        &parsed.artifact_type,
        &parsed.content,
        &parsed.params,
        &parsed.defaults,
        &parsed.asset_hashes,
    )
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM local_templates WHERE id = ?1", [id])?;
    expect_affected(n, "template", id)
}

#[cfg(test)]
mod b05 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn gap_local_templates_table_and_safe_param_substitution() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_templates')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RB05 gap: 缺少 local_templates 表与禁止表达式执行的安全参数替换/导入导出引擎 (schemaVersion/params/defaults/assetHashes)"
        );

        let tpl = save(
            &conn,
            None,
            "宣传卡片",
            "html",
            "<h1 style=\"color:{{accent}}\">{{title}}</h1>",
            &[
                TemplateParamDef {
                    key: "title".into(),
                    label: "标题".into(),
                    kind: "text".into(),
                    required: true,
                    default_value: None,
                },
                TemplateParamDef {
                    key: "accent".into(),
                    label: "主色".into(),
                    kind: "color".into(),
                    required: true,
                    default_value: Some("#168a49".into()),
                },
            ],
            &BTreeMap::new(),
            &[],
        )
        .unwrap();

        // 缺必填参数拒绝
        assert!(render(&conn, &tpl.id, &BTreeMap::new()).is_err());

        // 特殊字符按 HTML 转义
        let mut vals = BTreeMap::new();
        vals.insert("title".into(), "<script>alert(1)</script>".into());
        let out = render(&conn, &tpl.id, &vals).unwrap();
        assert!(!out.content.contains("<script>"));
        assert!(out.content.contains("&lt;script&gt;"));

        // 禁止表达式执行
        assert!(save(&conn, None, "坏模板", "html", "{{1+1}}", &[], &BTreeMap::new(), &[]).is_err());

        // 导出再导入撞名另存且渲染一致
        let exported = export_json(&conn, &tpl.id).unwrap();
        let imported = import_json(&conn, &exported).unwrap();
        assert_ne!(imported.id, tpl.id);
        assert!(imported.name.contains("导入副本"));
        let out2 = render(&conn, &imported.id, &vals).unwrap();
        assert_eq!(out.content, out2.content);

        // Second/third collisions produce distinct names instead of duplicate names.
        let imported2 = import_json(&conn, &exported).unwrap();
        let imported3 = import_json(&conn, &exported).unwrap();
        let names: Vec<String> = list(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.name.to_lowercase())
            .collect();
        let unique: std::collections::HashSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "collision names must stay unique: {names:?}");
        assert_ne!(imported2.id, imported3.id);
    }

    #[test]
    fn q02r2_09_b05_render_handles_spaced_placeholders_and_json_escaping_for_slides_and_sheet() {
        let conn = test_conn();
        let tpl = save(
            &conn,
            None,
            "JSON 模板",
            "slides",
            r#"{"title":"{{ title }}","note":"{{ note }}"}"#,
            &[
                TemplateParamDef {
                    key: "title".into(),
                    label: "标题".into(),
                    kind: "text".into(),
                    required: true,
                    default_value: None,
                },
                TemplateParamDef {
                    key: "note".into(),
                    label: "备注".into(),
                    kind: "text".into(),
                    required: false,
                    default_value: None,
                },
            ],
            &BTreeMap::new(),
            &[],
        )
        .unwrap();
        let mut vals = BTreeMap::new();
        vals.insert("title".into(), "含\"引号\"\n标题".into());
        vals.insert("note".into(), "a\\b".into());
        let out = render(&conn, &tpl.id, &vals).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(parsed["title"], "含\"引号\"\n标题");
        assert_eq!(parsed["note"], "a\\b");

        // Sheet target also receives JSON-string escaping.
        let sheet = save(
            &conn,
            None,
            "表格模板",
            "sheet",
            r#"{"sheetName":"{{ name }}"}"#,
            &[TemplateParamDef {
                key: "name".into(),
                label: "表名".into(),
                kind: "text".into(),
                required: true,
                default_value: None,
            }],
            &BTreeMap::new(),
            &[],
        )
        .unwrap();
        let mut sval = BTreeMap::new();
        sval.insert("name".into(), "季度\"汇总\"".into());
        let sout = render(&conn, &sheet.id, &sval).unwrap();
        let sheet_json: serde_json::Value = serde_json::from_str(&sout.content).unwrap();
        assert_eq!(sheet_json["sheetName"], "季度\"汇总\"");
    }
}

#[cfg(test)]
mod coverage_template_tests {
    use super::*;
    use crate::contract::ErrorKind;
    use crate::repo::test_conn;

    #[test]
    fn template_error_render_and_delete_paths_are_covered() {
        let conn = test_conn();

        // Unclosed placeholder rejected at save time.
        assert_eq!(
            save(&conn, None, "bad", "html", "{{unclosed", &[], &BTreeMap::new(), &[])
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        // Missing template maps to NotFound.
        assert_eq!(get(&conn, "missing").unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(export_json(&conn, "missing").unwrap_err().kind, ErrorKind::NotFound);

        // Color validation failure and optional empty parameter branch.
        let color_tpl = save(
            &conn,
            None,
            "颜色模板",
            "html",
            "<b>{{accent}}</b>",
            &[TemplateParamDef {
                key: "accent".into(),
                label: "主色".into(),
                kind: "color".into(),
                required: false,
                default_value: None,
            }],
            &BTreeMap::new(),
            &[],
        )
        .unwrap();
        let mut vals = BTreeMap::new();
        vals.insert("accent".into(), "red".into());
        assert_eq!(
            render(&conn, &color_tpl.id, &vals).unwrap_err().kind,
            ErrorKind::Invalid
        );
        vals.clear();
        let empty_out = render(&conn, &color_tpl.id, &vals).unwrap();
        assert_eq!(empty_out.content, "<b></b>");

        // Unknown placeholder parameter is rejected during render.
        let unknown = save(
            &conn,
            None,
            "未知参数",
            "html",
            "{{missingParam}}",
            &[],
            &BTreeMap::new(),
            &[],
        )
        .unwrap();
        assert_eq!(
            render(&conn, &unknown.id, &BTreeMap::new()).unwrap_err().kind,
            ErrorKind::Invalid
        );

        // Corrupt stored content is revalidated before rendering.
        conn.execute(
            "UPDATE local_templates SET content = '{{broken' WHERE id = ?1",
            [&unknown.id],
        )
        .unwrap();
        assert!(render(&conn, &unknown.id, &BTreeMap::new()).is_err());

        // Delete success then NotFound.
        delete(&conn, &color_tpl.id).unwrap();
        assert_eq!(
            delete(&conn, &color_tpl.id).unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Storage query failure propagates through optional().
        let conn2 = test_conn();
        conn2.execute_batch("DROP TABLE local_templates").unwrap();
        assert!(get(&conn2, "any").is_err());
    }
}
