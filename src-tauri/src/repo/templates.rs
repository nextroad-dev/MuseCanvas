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
        "chart" | "composition" => serde_json::to_string(value)
            .map(|s| s.trim_matches('"').to_owned())
            .unwrap_or_else(|_| value.to_owned()),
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
    let mut rendered = tpl.content.clone();
    for (k, v) in &resolved {
        rendered = rendered.replace(&format!("{{{{{k}}}}}"), v);
    }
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
    let mut final_name = parsed.name.trim().to_owned();
    if existing_names.iter().any(|n| n.eq_ignore_ascii_case(&final_name)) {
        final_name = format!("{final_name} (导入副本)");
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
    }
}
