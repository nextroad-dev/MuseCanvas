//! Strict validator for structured `chart` and `composition` Artifact JSON specs (schema v1).
//!
//! Mirrors the TypeScript validator in `src/features/artifact/spec.ts`. Shared positive and
//! negative fixtures live under `src-tauri/tests/fixtures/artifact/` and are verified by both
//! `cargo test` and `bun test`.

use crate::contract::{AppError, AppResult};
use serde_json::{Map, Value};
use std::collections::HashSet;

pub const MAX_ARTIFACT_SPEC_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_NODES: usize = 200;
pub const MAX_DEPTH: usize = 8;
pub const MAX_CHARTS: usize = 12;
pub const MAX_TOTAL_POINTS: usize = 20_000;
pub const MAX_SVG_BYTES: usize = 512 * 1024;
pub const MAX_TABLE_COLS: usize = 50;
pub const MAX_TABLE_ROWS: usize = 500;
pub const MAX_LIST_ITEMS: usize = 100;
pub const MAX_CATEGORIES: usize = 500;
pub const MAX_SERIES: usize = 20;
pub const MAX_PIE_ITEMS: usize = 50;
pub const MAX_RADAR_INDICATORS: usize = 20;
pub const MAX_RADAR_SERIES: usize = 10;
pub const MAX_HEATMAP_AXIS: usize = 60;

const DANGEROUS_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

struct Context {
    ids: HashSet<String>,
    nodes: usize,
    charts: usize,
    data_points: usize,
}

impl Context {
    fn new() -> Self {
        Self {
            ids: HashSet::new(),
            nodes: 0,
            charts: 0,
            data_points: 0,
        }
    }

    fn record_points(&mut self, count: usize, path: &str) -> AppResult<()> {
        self.data_points = self.data_points.saturating_add(count);
        if self.data_points > MAX_TOTAL_POINTS {
            return Err(err(
                path,
                &format!("total chart data points exceed limit of {MAX_TOTAL_POINTS}"),
            ));
        }
        Ok(())
    }
}

pub fn validate_chart_json(content: &str) -> AppResult<()> {
    let value = parse_json(content)?;
    let mut ctx = Context::new();
    validate_chart_value(&value, "$", &mut ctx)
}

#[path="composer.rs"]
pub mod composer;
pub fn validate_composition_json(content: &str) -> AppResult<()> {
    let value = parse_json(content)?;
    let obj = expect_object(&value, "$")?;
    if value["schemaVersion"] == 2 { return composer::validate(&value); }
    check_keys(
        obj,
        &["schemaVersion", "root", "_lockedNodeIds"],
        "$",
    )?;
    if let Some(locked) = obj.get("_lockedNodeIds") {
        validate_locked_node_ids_value(locked, "$._lockedNodeIds")?;
    }
    let schema_version = require_u64(obj, "schemaVersion", "$")?;
    if schema_version != 1 {
        return Err(err(
            "$.schemaVersion",
            &format!("unsupported schemaVersion {schema_version}; expected 1"),
        ));
    }
    let root = require_field(obj, "root", "$")?;
    let root_obj = expect_object(root, "$.root")?;
    let root_type = require_str(root_obj, "type", "$.root", 40, false)?;
    if root_type != "Page" {
        return Err(err("$.root.type", "root node must have type \"Page\""));
    }
    let mut ctx = Context::new();
    validate_node(root, "$.root", 1, &mut ctx)
}

fn parse_json(content: &str) -> AppResult<Value> {
    if content.len() > MAX_ARTIFACT_SPEC_BYTES {
        return Err(AppError::invalid("artifact content exceeds 2 MiB"));
    }
    if content.trim().is_empty() {
        return Err(AppError::invalid("artifact JSON content cannot be empty"));
    }
    serde_json::from_str(content)
        .map_err(|error| AppError::invalid(format!("invalid JSON syntax: {error}")))
}

fn err(path: &str, message: &str) -> AppError {
    AppError::invalid(format!("{path}: {message}"))
}

fn expect_object<'a>(value: &'a Value, path: &str) -> AppResult<&'a Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| err(path, "expected JSON object"))
}

fn expect_array<'a>(value: &'a Value, path: &str) -> AppResult<&'a Vec<Value>> {
    value
        .as_array()
        .ok_or_else(|| err(path, "expected JSON array"))
}

fn check_keys(obj: &Map<String, Value>, allowed: &[&str], path: &str) -> AppResult<()> {
    for key in obj.keys() {
        if DANGEROUS_KEYS.contains(&key.as_str()) {
            return Err(err(path, &format!("forbidden object key \"{key}\"")));
        }
        if !allowed.contains(&key.as_str()) {
            return Err(err(path, &format!("unknown property \"{key}\"")));
        }
    }
    Ok(())
}

/// Composition node keys additionally accept the restricted visual-editing metadata
/// `rect` (bounded finite box) and `locked` (boolean legacy inline marker).
fn check_node_keys(obj: &Map<String, Value>, allowed: &[&str], path: &str) -> AppResult<()> {
    for key in obj.keys() {
        if DANGEROUS_KEYS.contains(&key.as_str()) {
            return Err(err(path, &format!("forbidden object key \"{key}\"")));
        }
        if !allowed.contains(&key.as_str()) && key != "rect" && key != "locked" {
            return Err(err(path, &format!("unknown property \"{key}\"")));
        }
    }
    Ok(())
}

pub(crate) fn validate_node_rect(value: &Value, path: &str) -> AppResult<()> {
    let obj = expect_object(value, path)?;
    check_keys(obj, &["x", "y", "width", "height"], path)?;
    for key in ["x", "y", "width", "height"] {
        let n = require_finite_f64(require_field(obj, key, path)?, &format!("{path}.{key}"))?;
        if !(-1_000_000.0..=1_000_000.0).contains(&n) {
            return Err(err(
                &format!("{path}.{key}"),
                "rect coordinate must be within ±1,000,000",
            ));
        }
    }
    let width = require_finite_f64(require_field(obj, "width", path)?, &format!("{path}.width"))?;
    let height = require_finite_f64(require_field(obj, "height", path)?, &format!("{path}.height"))?;
    if width <= 0.0 || height <= 0.0 {
        return Err(err(path, "rect width and height must be greater than 0"));
    }
    Ok(())
}

pub(crate) fn validate_locked_node_ids_value(value: &Value, path: &str) -> AppResult<()> {
    let arr = expect_array(value, path)?;
    if arr.len() > MAX_NODES {
        return Err(err(path, &format!("at most {MAX_NODES} locked node ids")));
    }
    let mut seen = HashSet::new();
    for (i, item) in arr.iter().enumerate() {
        let s = item
            .as_str()
            .ok_or_else(|| err(&format!("{path}[{i}]"), "locked node id must be a string"))?;
        if s.is_empty()
            || s.len() > 64
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(err(
                &format!("{path}[{i}]"),
                "locked node id must contain only ASCII letters, digits, underscores, or hyphens",
            ));
        }
        if !seen.insert(s) {
            return Err(err(&format!("{path}[{i}]"), "duplicate locked node id"));
        }
    }
    Ok(())
}

fn require_field<'a>(obj: &'a Map<String, Value>, key: &str, path: &str) -> AppResult<&'a Value> {
    obj.get(key)
        .ok_or_else(|| err(&format!("{path}.{key}"), "missing required field"))
}

fn require_str<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
    path: &str,
    max_chars: usize,
    allow_empty: bool,
) -> AppResult<&'a str> {
    let field_path = format!("{path}.{key}");
    let value = require_field(obj, key, path)?;
    check_str(value, &field_path, max_chars, allow_empty)
}

fn opt_str<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
    path: &str,
    max_chars: usize,
    allow_empty: bool,
) -> AppResult<Option<&'a str>> {
    let Some(value) = obj.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let field_path = format!("{path}.{key}");
    Ok(Some(check_str(value, &field_path, max_chars, allow_empty)?))
}

fn check_str<'a>(
    value: &'a Value,
    path: &str,
    max_chars: usize,
    allow_empty: bool,
) -> AppResult<&'a str> {
    let s = value
        .as_str()
        .ok_or_else(|| err(path, "expected string"))?;
    if s.contains('\0') {
        return Err(err(path, "null byte is not allowed"));
    }
    if !allow_empty && s.trim().is_empty() {
        return Err(err(path, "string must not be empty"));
    }
    if s.chars().count() > max_chars {
        return Err(err(path, &format!("exceeds {max_chars} characters")));
    }
    Ok(s)
}

fn opt_bool(obj: &Map<String, Value>, key: &str, path: &str) -> AppResult<Option<bool>> {
    let Some(value) = obj.get(key) else {
        return Ok(None);
    };
    value
        .as_bool()
        .map(Some)
        .ok_or_else(|| err(&format!("{path}.{key}"), "expected boolean"))
}

fn require_u64(obj: &Map<String, Value>, key: &str, path: &str) -> AppResult<u64> {
    let field_path = format!("{path}.{key}");
    let value = require_field(obj, key, path)?;
    value
        .as_u64()
        .ok_or_else(|| err(&field_path, "expected non-negative integer"))
}

fn require_finite_f64(value: &Value, path: &str) -> AppResult<f64> {
    let num = value
        .as_f64()
        .ok_or_else(|| err(path, "expected finite number"))?;
    if !num.is_finite() {
        return Err(err(path, "number must be finite"));
    }
    Ok(num)
}

fn opt_enum(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
    allowed: &[&str],
) -> AppResult<()> {
    let Some(value) = obj.get(key) else {
        return Ok(());
    };
    let field_path = format!("{path}.{key}");
    let s = check_str(value, &field_path, 40, false)?;
    if !allowed.contains(&s) {
        return Err(err(
            &field_path,
            &format!("must be one of: {}", allowed.join(", ")),
        ));
    }
    Ok(())
}

fn check_icon_key(obj: &Map<String, Value>, key: &str, path: &str) -> AppResult<()> {
    if let Some(icon) = opt_str(obj, key, path, 48, false)? {
        if !icon
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(err(
                &format!("{path}.{key}"),
                "icon key must contain only lowercase letters, digits, or hyphens",
            ));
        }
    }
    Ok(())
}

/// Chart specs may carry an optional validated `datasetBindingId` linking them to a sheet dataset.
fn check_chart_keys(obj: &Map<String, Value>, allowed: &[&str], path: &str) -> AppResult<()> {
    if let Some(binding) = obj.get("datasetBindingId") {
        let _ = check_str(binding, &format!("{path}.datasetBindingId"), 128, false)?;
    }
    let mut rest = obj.clone();
    rest.remove("datasetBindingId");
    check_keys(&rest, allowed, path)
}

fn validate_chart_value(value: &Value, path: &str, ctx: &mut Context) -> AppResult<()> {
    ctx.charts += 1;
    if ctx.charts > MAX_CHARTS {
        return Err(err(path, &format!("chart count exceeds limit of {MAX_CHARTS}")));
    }
    let obj = expect_object(value, path)?;
    let schema_version = require_u64(obj, "schemaVersion", path)?;
    if schema_version != 1 {
        return Err(err(
            &format!("{path}.schemaVersion"),
            &format!("unsupported chart schemaVersion {schema_version}; expected 1"),
        ));
    }
    let kind = require_str(obj, "kind", path, 32, false)?;
    let _ = opt_str(obj, "title", path, 120, true)?;
    let _ = opt_str(obj, "subtitle", path, 200, true)?;
    let _ = opt_str(obj, "unit", path, 32, true)?;
    let _ = opt_bool(obj, "showLegend", path)?;
    let _ = opt_bool(obj, "showZoom", path)?;

    match kind {
        "line" | "area" | "bar" | "stackedBar" => {
            check_chart_keys(
                obj,
                &[
                    "schemaVersion",
                    "kind",
                    "title",
                    "subtitle",
                    "unit",
                    "showLegend",
                    "showZoom",
                    "categories",
                    "series",
                ],
                path,
            )?;
            let categories = expect_array(
                require_field(obj, "categories", path)?,
                &format!("{path}.categories"),
            )?;
            if categories.is_empty() || categories.len() > MAX_CATEGORIES {
                return Err(err(
                    &format!("{path}.categories"),
                    &format!("must contain 1 to {MAX_CATEGORIES} items"),
                ));
            }
            for (i, cat) in categories.iter().enumerate() {
                check_str(cat, &format!("{path}.categories[{i}]"), 80, false)?;
            }
            let series = expect_array(
                require_field(obj, "series", path)?,
                &format!("{path}.series"),
            )?;
            if series.is_empty() || series.len() > MAX_SERIES {
                return Err(err(
                    &format!("{path}.series"),
                    &format!("must contain 1 to {MAX_SERIES} series"),
                ));
            }
            for (i, item) in series.iter().enumerate() {
                let s_path = format!("{path}.series[{i}]");
                let s_obj = expect_object(item, &s_path)?;
                check_chart_keys(s_obj, &["name", "values"], &s_path)?;
                require_str(s_obj, "name", &s_path, 80, false)?;
                let values = expect_array(
                    require_field(s_obj, "values", &s_path)?,
                    &format!("{s_path}.values"),
                )?;
                if values.len() != categories.len() {
                    return Err(err(
                        &format!("{s_path}.values"),
                        &format!("expected {} items to match categories, got {}", categories.len(), values.len()),
                    ));
                }
                for (j, v) in values.iter().enumerate() {
                    if !v.is_null() {
                        require_finite_f64(v, &format!("{s_path}.values[{j}]"))?;
                    }
                }
                ctx.record_points(values.len(), &format!("{s_path}.values"))?;
            }
        }
        "pie" | "donut" => {
            check_chart_keys(
                obj,
                &[
                    "schemaVersion",
                    "kind",
                    "title",
                    "subtitle",
                    "unit",
                    "showLegend",
                    "showZoom",
                    "data",
                ],
                path,
            )?;
            let data = expect_array(
                require_field(obj, "data", path)?,
                &format!("{path}.data"),
            )?;
            if data.is_empty() || data.len() > MAX_PIE_ITEMS {
                return Err(err(
                    &format!("{path}.data"),
                    &format!("must contain 1 to {MAX_PIE_ITEMS} slices"),
                ));
            }
            for (i, item) in data.iter().enumerate() {
                let d_path = format!("{path}.data[{i}]");
                let d_obj = expect_object(item, &d_path)?;
                check_chart_keys(d_obj, &["name", "value"], &d_path)?;
                require_str(d_obj, "name", &d_path, 80, false)?;
                let v = require_finite_f64(require_field(d_obj, "value", &d_path)?, &format!("{d_path}.value"))?;
                if v < 0.0 {
                    return Err(err(&format!("{d_path}.value"), "pie/donut value must be >= 0"));
                }
            }
            ctx.record_points(data.len(), &format!("{path}.data"))?;
        }
        "scatter" => {
            check_chart_keys(
                obj,
                &[
                    "schemaVersion",
                    "kind",
                    "title",
                    "subtitle",
                    "unit",
                    "showLegend",
                    "showZoom",
                    "xAxisLabel",
                    "yAxisLabel",
                    "series",
                ],
                path,
            )?;
            let _ = opt_str(obj, "xAxisLabel", path, 64, true)?;
            let _ = opt_str(obj, "yAxisLabel", path, 64, true)?;
            let series = expect_array(
                require_field(obj, "series", path)?,
                &format!("{path}.series"),
            )?;
            if series.is_empty() || series.len() > MAX_SERIES {
                return Err(err(
                    &format!("{path}.series"),
                    &format!("must contain 1 to {MAX_SERIES} series"),
                ));
            }
            for (i, item) in series.iter().enumerate() {
                let s_path = format!("{path}.series[{i}]");
                let s_obj = expect_object(item, &s_path)?;
                check_chart_keys(s_obj, &["name", "points"], &s_path)?;
                require_str(s_obj, "name", &s_path, 80, false)?;
                let points = expect_array(
                    require_field(s_obj, "points", &s_path)?,
                    &format!("{s_path}.points"),
                )?;
                if points.is_empty() {
                    return Err(err(&format!("{s_path}.points"), "must contain at least 1 point"));
                }
                for (j, pt) in points.iter().enumerate() {
                    let pt_path = format!("{s_path}.points[{j}]");
                    let pair = expect_array(pt, &pt_path)?;
                    if pair.len() != 2 {
                        return Err(err(&pt_path, "expected [x, y] coordinate pair"));
                    }
                    require_finite_f64(&pair[0], &format!("{pt_path}[0]"))?;
                    require_finite_f64(&pair[1], &format!("{pt_path}[1]"))?;
                }
                ctx.record_points(points.len(), &format!("{s_path}.points"))?;
            }
        }
        "radar" => {
            check_chart_keys(
                obj,
                &[
                    "schemaVersion",
                    "kind",
                    "title",
                    "subtitle",
                    "unit",
                    "showLegend",
                    "showZoom",
                    "indicators",
                    "series",
                ],
                path,
            )?;
            let indicators = expect_array(
                require_field(obj, "indicators", path)?,
                &format!("{path}.indicators"),
            )?;
            if indicators.len() < 3 || indicators.len() > MAX_RADAR_INDICATORS {
                return Err(err(
                    &format!("{path}.indicators"),
                    &format!("must contain 3 to {MAX_RADAR_INDICATORS} indicators"),
                ));
            }
            for (i, item) in indicators.iter().enumerate() {
                let i_path = format!("{path}.indicators[{i}]");
                let i_obj = expect_object(item, &i_path)?;
                check_chart_keys(i_obj, &["name", "max"], &i_path)?;
                require_str(i_obj, "name", &i_path, 80, false)?;
                let max_val = require_finite_f64(require_field(i_obj, "max", &i_path)?, &format!("{i_path}.max"))?;
                if max_val <= 0.0 {
                    return Err(err(&format!("{i_path}.max"), "indicator max must be > 0"));
                }
            }
            let series = expect_array(
                require_field(obj, "series", path)?,
                &format!("{path}.series"),
            )?;
            if series.is_empty() || series.len() > MAX_RADAR_SERIES {
                return Err(err(
                    &format!("{path}.series"),
                    &format!("must contain 1 to {MAX_RADAR_SERIES} series"),
                ));
            }
            for (i, item) in series.iter().enumerate() {
                let s_path = format!("{path}.series[{i}]");
                let s_obj = expect_object(item, &s_path)?;
                check_chart_keys(s_obj, &["name", "values"], &s_path)?;
                require_str(s_obj, "name", &s_path, 80, false)?;
                let values = expect_array(
                    require_field(s_obj, "values", &s_path)?,
                    &format!("{s_path}.values"),
                )?;
                if values.len() != indicators.len() {
                    return Err(err(
                        &format!("{s_path}.values"),
                        &format!("expected {} values to match indicators, got {}", indicators.len(), values.len()),
                    ));
                }
                for (j, v) in values.iter().enumerate() {
                    let n = require_finite_f64(v, &format!("{s_path}.values[{j}]"))?;
                    if n < 0.0 {
                        return Err(err(&format!("{s_path}.values[{j}]"), "radar value must be >= 0"));
                    }
                }
                ctx.record_points(values.len(), &format!("{s_path}.values"))?;
            }
        }
        "heatmap" => {
            check_chart_keys(
                obj,
                &[
                    "schemaVersion",
                    "kind",
                    "title",
                    "subtitle",
                    "unit",
                    "showLegend",
                    "showZoom",
                    "xCategories",
                    "yCategories",
                    "values",
                ],
                path,
            )?;
            let xs = expect_array(
                require_field(obj, "xCategories", path)?,
                &format!("{path}.xCategories"),
            )?;
            let ys = expect_array(
                require_field(obj, "yCategories", path)?,
                &format!("{path}.yCategories"),
            )?;
            if xs.is_empty() || xs.len() > MAX_HEATMAP_AXIS {
                return Err(err(
                    &format!("{path}.xCategories"),
                    &format!("must contain 1 to {MAX_HEATMAP_AXIS} items"),
                ));
            }
            if ys.is_empty() || ys.len() > MAX_HEATMAP_AXIS {
                return Err(err(
                    &format!("{path}.yCategories"),
                    &format!("must contain 1 to {MAX_HEATMAP_AXIS} items"),
                ));
            }
            for (i, x) in xs.iter().enumerate() {
                check_str(x, &format!("{path}.xCategories[{i}]"), 64, false)?;
            }
            for (i, y) in ys.iter().enumerate() {
                check_str(y, &format!("{path}.yCategories[{i}]"), 64, false)?;
            }
            let values = expect_array(
                require_field(obj, "values", path)?,
                &format!("{path}.values"),
            )?;
            for (i, item) in values.iter().enumerate() {
                let v_path = format!("{path}.values[{i}]");
                let triple = expect_array(item, &v_path)?;
                if triple.len() != 3 {
                    return Err(err(&v_path, "expected [xIndex, yIndex, value] triple"));
                }
                let xi = triple[0]
                    .as_u64()
                    .ok_or_else(|| err(&format!("{v_path}[0]"), "expected non-negative integer"))?;
                let yi = triple[1]
                    .as_u64()
                    .ok_or_else(|| err(&format!("{v_path}[1]"), "expected non-negative integer"))?;
                if xi as usize >= xs.len() {
                    return Err(err(&format!("{v_path}[0]"), "x index out of bounds"));
                }
                if yi as usize >= ys.len() {
                    return Err(err(&format!("{v_path}[1]"), "y index out of bounds"));
                }
                if !triple[2].is_null() {
                    require_finite_f64(&triple[2], &format!("{v_path}[2]"))?;
                }
            }
            ctx.record_points(values.len(), &format!("{path}.values"))?;
        }
        other => {
            return Err(err(
                &format!("{path}.kind"),
                &format!("unsupported chart kind \"{other}\""),
            ));
        }
    }
    Ok(())
}

fn validate_children(obj: &Map<String, Value>, path: &str, depth: usize, ctx: &mut Context) -> AppResult<()> {
    let children = expect_array(
        require_field(obj, "children", path)?,
        &format!("{path}.children"),
    )?;
    for (i, child) in children.iter().enumerate() {
        validate_node(child, &format!("{path}.children[{i}]"), depth + 1, ctx)?;
    }
    Ok(())
}

fn validate_node(value: &Value, path: &str, depth: usize, ctx: &mut Context) -> AppResult<()> {
    if depth > MAX_DEPTH {
        return Err(err(path, &format!("nesting depth exceeds limit of {MAX_DEPTH}")));
    }
    ctx.nodes += 1;
    if ctx.nodes > MAX_NODES {
        return Err(err(path, &format!("node count exceeds limit of {MAX_NODES}")));
    }

    let obj = expect_object(value, path)?;
    let id = require_str(obj, "id", path, 64, false)?;
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(err(
            &format!("{path}.id"),
            "id must contain only ASCII letters, digits, underscores, or hyphens",
        ));
    }
    if !ctx.ids.insert(id.to_owned()) {
        return Err(err(&format!("{path}.id"), &format!("duplicate node id \"{id}\"")));
    }
    if let Some(rect) = obj.get("rect") {
        validate_node_rect(rect, &format!("{path}.rect"))?;
    }
    if let Some(locked) = obj.get("locked") {
        if !locked.is_boolean() {
            return Err(err(&format!("{path}.locked"), "must be a boolean"));
        }
    }

    let node_type = require_str(obj, "type", path, 40, false)?;
    match node_type {
        "Page" => {
            check_node_keys(obj, &["id", "type", "title", "subtitle", "children"], path)?;
            let _ = opt_str(obj, "title", path, 160, true)?;
            let _ = opt_str(obj, "subtitle", path, 280, true)?;
            validate_children(obj, path, depth, ctx)?;
        }
        "Section" => {
            check_node_keys(obj, &["id", "type", "title", "description", "children"], path)?;
            let _ = opt_str(obj, "title", path, 160, true)?;
            let _ = opt_str(obj, "description", path, 400, true)?;
            validate_children(obj, path, depth, ctx)?;
        }
        "Grid" => {
            check_node_keys(obj, &["id", "type", "columns", "gap", "children"], path)?;
            let cols = require_u64(obj, "columns", path)?;
            if !(1..=4).contains(&cols) {
                return Err(err(&format!("{path}.columns"), "must be an integer between 1 and 4"));
            }
            opt_enum(obj, "gap", path, &["sm", "md", "lg"])?;
            validate_children(obj, path, depth, ctx)?;
        }
        "Stack" => {
            check_node_keys(obj, &["id", "type", "direction", "gap", "align", "children"], path)?;
            opt_enum(obj, "direction", path, &["vertical", "horizontal"])?;
            opt_enum(obj, "gap", path, &["sm", "md", "lg"])?;
            opt_enum(obj, "align", path, &["start", "center", "end", "stretch"])?;
            validate_children(obj, path, depth, ctx)?;
        }
        "Divider" => {
            check_node_keys(obj, &["id", "type", "label"], path)?;
            let _ = opt_str(obj, "label", path, 80, true)?;
        }
        "Heading" => {
            check_node_keys(obj, &["id", "type", "text", "level"], path)?;
            require_str(obj, "text", path, 240, false)?;
            if let Some(level) = obj.get("level") {
                let n = level
                    .as_u64()
                    .ok_or_else(|| err(&format!("{path}.level"), "must be 1, 2, 3, or 4"))?;
                if !(1..=4).contains(&n) {
                    return Err(err(&format!("{path}.level"), "must be 1, 2, 3, or 4"));
                }
            }
        }
        "Text" => {
            check_node_keys(obj, &["id", "type", "text", "tone", "size"], path)?;
            require_str(obj, "text", path, 16_000, false)?;
            opt_enum(obj, "tone", path, &["default", "muted", "accent", "success", "warning", "danger"])?;
            opt_enum(obj, "size", path, &["sm", "base", "lg"])?;
        }
        "Html" => {
            check_node_keys(obj,&["id","type","content"],path)?;
            require_str(obj,"content",path,256000,false)?;
        }
        "Chat" => {
            check_node_keys(obj,&["id","type","title"],path)?;
            require_str(obj,"title",path,160,false)?;
        }
        "ChatSnapshot" => {
            check_node_keys(obj,&["id","type","messages"],path)?;
            let rows=expect_array(require_field(obj,"messages",path)?,path)?;
            if rows.is_empty() || rows.len()>100 {return Err(err(path,"invalid message count"));}
            for row in rows {
                let m=expect_object(row,path)?;
                check_keys(m,&["role","text"],path)?;
                if !matches!(row["role"].as_str(),Some("user"|"assistant")) {return Err(err(path,"invalid role"));}
                require_str(m,"text",path,64000,false)?;
            }
        }
        "Markdown" => {
            check_node_keys(obj, &["id", "type", "content"], path)?;
            require_str(obj, "content", path, 64_000, false)?;
        }
        "Callout" => {
            check_node_keys(obj, &["id", "type", "tone", "title", "text", "icon"], path)?;
            opt_enum(obj, "tone", path, &["info", "success", "warning", "danger", "neutral"])?;
            let _ = opt_str(obj, "title", path, 160, true)?;
            require_str(obj, "text", path, 4_000, false)?;
            check_icon_key(obj, "icon", path)?;
        }
        "Quote" => {
            check_node_keys(obj, &["id", "type", "text", "author"], path)?;
            require_str(obj, "text", path, 4_000, false)?;
            let _ = opt_str(obj, "author", path, 120, true)?;
        }
        "Code" => {
            check_node_keys(obj, &["id", "type", "code", "language", "title"], path)?;
            require_str(obj, "code", path, 64_000, true)?;
            let _ = opt_str(obj, "language", path, 48, true)?;
            let _ = opt_str(obj, "title", path, 120, true)?;
        }
        "Icon" => {
            check_node_keys(obj, &["id", "type", "name", "label", "size", "tone"], path)?;
            let name = require_str(obj, "name", path, 48, false)?;
            if !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(err(
                    &format!("{path}.name"),
                    "icon name must contain only lowercase letters, digits, or hyphens",
                ));
            }
            let _ = opt_str(obj, "label", path, 80, true)?;
            opt_enum(obj, "size", path, &["sm", "md", "lg"])?;
            opt_enum(obj, "tone", path, &["default", "muted", "accent", "success", "warning", "danger"])?;
        }
        "Badge" => {
            check_node_keys(obj, &["id", "type", "text", "tone", "icon"], path)?;
            require_str(obj, "text", path, 48, false)?;
            opt_enum(obj, "tone", path, &["neutral", "accent", "success", "warning", "danger", "info"])?;
            check_icon_key(obj, "icon", path)?;
        }
        "List" => {
            check_node_keys(obj, &["id", "type", "ordered", "items"], path)?;
            let _ = opt_bool(obj, "ordered", path)?;
            let items = expect_array(require_field(obj, "items", path)?, &format!("{path}.items"))?;
            if items.is_empty() || items.len() > MAX_LIST_ITEMS {
                return Err(err(
                    &format!("{path}.items"),
                    &format!("must contain 1 to {MAX_LIST_ITEMS} items"),
                ));
            }
            for (i, item) in items.iter().enumerate() {
                let i_path = format!("{path}.items[{i}]");
                if item.is_string() {
                    check_str(item, &i_path, 600, false)?;
                } else {
                    let i_obj = expect_object(item, &i_path)?;
                    check_keys(i_obj, &["text", "icon", "detail"], &i_path)?;
                    require_str(i_obj, "text", &i_path, 600, false)?;
                    check_icon_key(i_obj, "icon", &i_path)?;
                    let _ = opt_str(i_obj, "detail", &i_path, 600, true)?;
                }
            }
        }
        "Timeline" => {
            check_node_keys(obj, &["id", "type", "items"], path)?;
            let items = expect_array(require_field(obj, "items", path)?, &format!("{path}.items"))?;
            if items.is_empty() || items.len() > MAX_LIST_ITEMS {
                return Err(err(
                    &format!("{path}.items"),
                    &format!("must contain 1 to {MAX_LIST_ITEMS} items"),
                ));
            }
            for (i, item) in items.iter().enumerate() {
                let i_path = format!("{path}.items[{i}]");
                let i_obj = expect_object(item, &i_path)?;
                check_keys(i_obj, &["time", "title", "description", "status", "icon"], &i_path)?;
                require_str(i_obj, "time", &i_path, 64, false)?;
                require_str(i_obj, "title", &i_path, 160, false)?;
                let _ = opt_str(i_obj, "description", &i_path, 800, true)?;
                opt_enum(i_obj, "status", &i_path, &["done", "current", "upcoming", "warning", "danger"])?;
                check_icon_key(i_obj, "icon", &i_path)?;
            }
        }
        "Steps" => {
            check_node_keys(obj, &["id", "type", "items"], path)?;
            let items = expect_array(require_field(obj, "items", path)?, &format!("{path}.items"))?;
            if items.is_empty() || items.len() > 24 {
                return Err(err(&format!("{path}.items"), "must contain 1 to 24 steps"));
            }
            for (i, item) in items.iter().enumerate() {
                let i_path = format!("{path}.items[{i}]");
                let i_obj = expect_object(item, &i_path)?;
                check_keys(i_obj, &["title", "description", "status"], &i_path)?;
                require_str(i_obj, "title", &i_path, 160, false)?;
                let _ = opt_str(i_obj, "description", &i_path, 600, true)?;
                opt_enum(i_obj, "status", &i_path, &["done", "current", "upcoming"])?;
            }
        }
        "Metric" => {
            check_keys(
                obj,
                &["id", "type", "label", "value", "unit", "delta", "deltaTone", "description", "icon"],
                path,
            )?;
            require_str(obj, "label", path, 80, false)?;
            let val = require_field(obj, "value", path)?;
            if val.is_string() {
                check_str(val, &format!("{path}.value"), 40, false)?;
            } else {
                require_finite_f64(val, &format!("{path}.value"))?;
            }
            let _ = opt_str(obj, "unit", path, 24, true)?;
            let _ = opt_str(obj, "delta", path, 48, true)?;
            opt_enum(obj, "deltaTone", path, &["positive", "negative", "neutral"])?;
            let _ = opt_str(obj, "description", path, 240, true)?;
            check_icon_key(obj, "icon", path)?;
        }
        "Progress" => {
            check_node_keys(obj, &["id", "type", "label", "value", "max", "unit", "tone", "showValue"], path)?;
            require_str(obj, "label", path, 120, false)?;
            let val = require_finite_f64(require_field(obj, "value", path)?, &format!("{path}.value"))?;
            if val < 0.0 {
                return Err(err(&format!("{path}.value"), "progress value must be >= 0"));
            }
            if let Some(max_val) = obj.get("max") {
                let m = require_finite_f64(max_val, &format!("{path}.max"))?;
                if m <= 0.0 {
                    return Err(err(&format!("{path}.max"), "progress max must be > 0"));
                }
            }
            let _ = opt_str(obj, "unit", path, 24, true)?;
            opt_enum(obj, "tone", path, &["default", "accent", "success", "warning", "danger"])?;
            let _ = opt_bool(obj, "showValue", path)?;
        }
        "Table" => {
            check_node_keys(obj, &["id", "type", "caption", "columns", "rows"], path)?;
            let _ = opt_str(obj, "caption", path, 160, true)?;
            let cols = expect_array(require_field(obj, "columns", path)?, &format!("{path}.columns"))?;
            if cols.is_empty() || cols.len() > MAX_TABLE_COLS {
                return Err(err(
                    &format!("{path}.columns"),
                    &format!("must contain 1 to {MAX_TABLE_COLS} columns"),
                ));
            }
            let mut col_keys = HashSet::new();
            for (i, col) in cols.iter().enumerate() {
                let c_path = format!("{path}.columns[{i}]");
                let c_obj = expect_object(col, &c_path)?;
                check_keys(c_obj, &["key", "label", "align"], &c_path)?;
                let key = require_str(c_obj, "key", &c_path, 48, false)?;
                if DANGEROUS_KEYS.contains(&key) {
                    return Err(err(&format!("{c_path}.key"), "forbidden column key"));
                }
                if !col_keys.insert(key.to_owned()) {
                    return Err(err(&format!("{c_path}.key"), &format!("duplicate column key \"{key}\"")));
                }
                require_str(c_obj, "label", &c_path, 80, false)?;
                opt_enum(c_obj, "align", &c_path, &["left", "center", "right"])?;
            }
            let rows = expect_array(require_field(obj, "rows", path)?, &format!("{path}.rows"))?;
            if rows.len() > MAX_TABLE_ROWS {
                return Err(err(
                    &format!("{path}.rows"),
                    &format!("must contain at most {MAX_TABLE_ROWS} rows"),
                ));
            }
            for (i, row) in rows.iter().enumerate() {
                let r_path = format!("{path}.rows[{i}]");
                let r_obj = expect_object(row, &r_path)?;
                for (k, v) in r_obj {
                    if DANGEROUS_KEYS.contains(&k.as_str()) {
                        return Err(err(&r_path, &format!("forbidden key \"{k}\"")));
                    }
                    if !col_keys.contains(k.as_str()) {
                        return Err(err(&r_path, &format!("unknown column key \"{k}\"")));
                    }
                    match v {
                        Value::Null | Value::Bool(_) | Value::String(_) => {
                            if let Some(s) = v.as_str() {
                                if s.chars().count() > 500 {
                                    return Err(err(&format!("{r_path}.{k}"), "cell exceeds 500 characters"));
                                }
                            }
                        }
                        Value::Number(n) => {
                            if !n.as_f64().is_some_and(f64::is_finite) {
                                return Err(err(&format!("{r_path}.{k}"), "cell number must be finite"));
                            }
                        }
                        _ => {
                            return Err(err(&format!("{r_path}.{k}"), "cell must be string, number, boolean, or null"));
                        }
                    }
                }
            }
        }
        "Chart" => {
            check_node_keys(obj, &["id", "type", "spec"], path)?;
            let spec = require_field(obj, "spec", path)?;
            validate_chart_value(spec, &format!("{path}.spec"), ctx)?;
        }
        "Svg" => {
            check_node_keys(obj, &["id", "type", "content", "title", "height"], path)?;
            let content = require_str(obj, "content", path, MAX_SVG_BYTES, false)?;
            if content.len() > MAX_SVG_BYTES {
                return Err(err(&format!("{path}.content"), "SVG exceeds 512 KiB"));
            }
            if !content.to_ascii_lowercase().contains("<svg") {
                return Err(err(&format!("{path}.content"), "expected <svg> root element"));
            }
            let _ = opt_str(obj, "title", path, 160, true)?;
            if let Some(h) = obj.get("height") {
                let n = require_finite_f64(h, &format!("{path}.height"))?;
                if !(40.0..=1600.0).contains(&n) {
                    return Err(err(&format!("{path}.height"), "height must be between 40 and 1600"));
                }
            }
        }
        other => {
            return Err(err(
                &format!("{path}.type"),
                &format!("unsupported component type \"{other}\""),
            ));
        }
    }
    Ok(())
}

/// Applies a restricted visual patch (`text`, whitelisted `stylePatch`, `assetId`) ONLY to
/// selected `nodeIds` in a Composition document, rejecting unknown/dangerous attributes and
/// re-validating the resulting spec before returning.
pub fn apply_visual_patch(
    content: &str,
    patch: &crate::contract::CompositionVisualPatch,
) -> AppResult<String> {
    apply_visual_patch_with_assets(content, patch, None, None)
}

/// Full variant used by commands that have already resolved a real asset from the asset store:
/// `asset_svg` supplies sanitized SVG markup (used to replace `Svg` node content) and
/// `asset_data_url` supplies a safe data URL for Markdown image nodes.
pub fn apply_visual_patch_with_assets(
    content: &str,
    patch: &crate::contract::CompositionVisualPatch,
    asset_svg: Option<&str>,
    asset_data_url: Option<&str>,
) -> AppResult<String> {
    if patch.node_ids.is_empty() {
        return Err(AppError::invalid("至少选择一个节点以应用可视化补丁"));
    }
    const ALLOWED_STYLE_KEYS: &[&str] = &["tone", "size", "align", "gap", "level", "direction", "columns"];
    let style_map = if let Some(ref sp) = patch.style_patch {
        let obj = sp
            .as_object()
            .ok_or_else(|| AppError::invalid("stylePatch 必须是 JSON 对象"))?;
        for k in obj.keys() {
            if DANGEROUS_KEYS.contains(&k.as_str())
                || k.to_ascii_lowercase().starts_with("on")
                || !ALLOWED_STYLE_KEYS.contains(&k.as_str())
            {
                return Err(AppError::invalid(format!(
                    "拒绝非法或不安全的可视化样式属性：{k}"
                )));
            }
        }
        Some(obj)
    } else {
        None
    };

    if let Some(ref aid) = patch.asset_id {
        let trimmed = aid.trim();
        if trimmed.is_empty()
            || trimmed.contains("..")
            || trimmed.contains('/')
            || trimmed.contains('\\')
        {
            return Err(AppError::invalid("非法的图片资源标识"));
        }
    }

    let mut root_val: Value = serde_json::from_str(content)
        .map_err(|e| AppError::invalid(format!("Composition JSON 解析失败：{e}")))?;
    let targets: HashSet<&str> = patch.node_ids.iter().map(|s| s.as_str()).collect();
    let mut locked_ids: HashSet<String> = root_val
        .get("_lockedNodeIds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();
    fn collect_locked_inline(node: &Value, out: &mut HashSet<String>) {
        if node.get("locked").and_then(Value::as_bool) == Some(true) {
            if let Some(id) = node.get("id").and_then(Value::as_str) {
                out.insert(id.to_owned());
            }
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                collect_locked_inline(child, out);
            }
        }
    }
    if let Some(root) = root_val.get("root") {
        collect_locked_inline(root, &mut locked_ids);
    }
    // Composition schemaVersion 2 stores editable leaves in the flat `components` pool and
    // containers (Page/Section/Grid/Stack) in the `layout` tree. A visual patch may target either
    // an editable leaf component or a layout container, and must write schema-valid fields.
    if root_val.get("schemaVersion").and_then(Value::as_u64) == Some(2) {
        fn find_layout_container_mut<'a>(node: &'a mut Value, target_id: &str) -> Option<&'a mut Value> {
            if node.get("ref").is_none()
                && node.get("id").and_then(Value::as_str) == Some(target_id)
            {
                return Some(node);
            }
            if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
                for child in children {
                    if let Some(found) = find_layout_container_mut(child, target_id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        let rendered = crate::artifact_spec::composer::rendered(&root_val)?;
        collect_locked_inline(&rendered, &mut locked_ids);
        let mut matched_v2 = 0usize;
        for node_id in &patch.node_ids {
            if locked_ids.contains(node_id) {
                return Err(AppError::invalid(format!(
                    "节点「{node_id}」已锁定，禁止应用可视化样式或图片补丁"
                )));
            }
            let component_opt = root_val
                .get_mut("components")
                .and_then(Value::as_object_mut)
                .and_then(|pool| pool.get_mut(node_id));
            if let Some(component) = component_opt {
                let node_type = component
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let Some(props) = component.get_mut("props").and_then(Value::as_object_mut) else {
                    return Err(AppError::invalid(format!("v2 组件 {node_id} 缺少 props")));
                };
                if let Some(new_text) = patch.text.as_deref() {
                    match node_type.as_str() {
                        "Heading" | "Text" | "Callout" | "Quote" | "Badge" => {
                            props.insert("text".into(), Value::String(new_text.to_owned()));
                        }
                        // Markdown schema only allows `content`; writing `text` fails validation.
                        "Markdown" => {
                            props.insert("content".into(), Value::String(new_text.to_owned()));
                        }
                        _ => {
                            return Err(AppError::invalid(format!(
                                "v2 节点 {node_id}（{node_type}）不支持文本替换补丁"
                            )));
                        }
                    }
                }
                if let Some(smap) = style_map {
                    let mut applied_style = 0usize;
                    for (k, v) in smap {
                        let allowed_for_node = matches!(
                            (node_type.as_str(), k.as_str()),
                            ("Text", "tone" | "size")
                                | ("Heading", "level")
                                | ("Callout" | "Badge" | "Progress", "tone")
                                | ("Icon", "size" | "tone")
                        );
                        if allowed_for_node {
                            if node_type == "Text" && k == "size" && v.as_str() == Some("md") {
                                props.insert("size".into(), Value::String("base".into()));
                            } else {
                                props.insert(k.clone(), v.clone());
                            }
                            applied_style += 1;
                        }
                    }
                    if !smap.is_empty() && applied_style == 0 {
                        return Err(AppError::invalid(format!(
                            "v2 节点 {node_id}（{node_type}）不支持所选样式属性"
                        )));
                    }
                }
                if let Some(aid) = patch.asset_id.as_deref() {
                    match node_type.as_str() {
                        "Svg" => {
                            if let Some(svg) = asset_svg {
                                props.insert("content".into(), Value::String(svg.to_owned()));
                            }
                            props.insert("title".into(), Value::String(format!("图片 {aid}")));
                        }
                        "Markdown" => {
                            let existing = props
                                .get("content")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned();
                            let url = asset_data_url
                                .map(ToOwned::to_owned)
                                .unwrap_or_else(|| format!("asset://{aid}"));
                            props.insert(
                                "content".into(),
                                Value::String(format!("{existing}\n![asset]({url})")),
                            );
                        }
                        _ => {
                            return Err(AppError::invalid(format!(
                                "v2 节点 {node_id}（{node_type}）不支持图片资源补丁"
                            )));
                        }
                    }
                }
                matched_v2 += 1;
                continue;
            }
            // Containers (Page/Section/Grid/Stack) live in the layout tree, not in `components`.
            let Some(container) = root_val
                .get_mut("layout")
                .and_then(|layout| find_layout_container_mut(layout, node_id))
            else {
                return Err(AppError::not_found(format!(
                    "未找到可编辑的 v2 组件或容器节点 {node_id}"
                )));
            };
            let node_type = container
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if !matches!(node_type.as_str(), "Page" | "Section" | "Grid" | "Stack") {
                return Err(AppError::not_found(format!(
                    "未找到可编辑的 v2 组件或容器节点 {node_id}"
                )));
            }
            if let Some(smap) = style_map {
                let mut applied_style = 0usize;
                for (k, v) in smap {
                    let allowed_for_container = matches!(
                        (node_type.as_str(), k.as_str()),
                        ("Grid", "columns" | "gap") | ("Stack", "direction" | "gap" | "align")
                    );
                    if allowed_for_container {
                        if let Some(obj) = container.as_object_mut() {
                            obj.insert(k.clone(), v.clone());
                        }
                        applied_style += 1;
                    }
                }
                if !smap.is_empty() && applied_style == 0 {
                    return Err(AppError::invalid(format!(
                        "v2 容器 {node_id}（{node_type}）不支持所选样式属性"
                    )));
                }
            }
            if let Some(new_text) = patch.text.as_deref() {
                match node_type.as_str() {
                    "Page" | "Section" => {
                        if let Some(obj) = container.as_object_mut() {
                            obj.insert("title".into(), Value::String(new_text.to_owned()));
                        }
                    }
                    _ => {
                        return Err(AppError::invalid(format!(
                            "v2 容器 {node_id}（{node_type}）不支持文本替换补丁"
                        )));
                    }
                }
            }
            if patch.asset_id.is_some() {
                return Err(AppError::invalid(format!(
                    "v2 容器 {node_id}（{node_type}）不支持图片资源补丁"
                )));
            }
            matched_v2 += 1;
        }
        if matched_v2 == 0 {
            return Err(AppError::not_found("未在 Composition v2 中找到选中的节点 ID"));
        }
        let serialized = serde_json::to_string_pretty(&root_val)?;
        validate_composition_json(&serialized)?;
        return Ok(serialized);
    }
    let mut matched = 0usize;

    #[allow(clippy::too_many_arguments)]
    fn patch_node(
        val: &mut Value,
        targets: &HashSet<&str>,
        text: Option<&str>,
        style_map: Option<&Map<String, Value>>,
        asset_id: Option<&str>,
        asset_svg: Option<&str>,
        asset_data_url: Option<&str>,
        locked_ids: &HashSet<String>,
        ancestor_locked: bool,
        matched: &mut usize,
    ) -> AppResult<()> {
        let Some(obj) = val.as_object_mut() else {
            return Ok(());
        };
        let node_id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let is_selected = !node_id.is_empty() && targets.contains(node_id.as_str());
        if is_selected {
            *matched += 1;
            if ancestor_locked || locked_ids.contains(&node_id) {
                return Err(AppError::invalid(format!(
                    "节点「{node_id}」已锁定，禁止应用可视化样式或图片补丁"
                )));
            }
            let node_type = obj
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            if let Some(new_text) = text {
                match node_type.as_str() {
                    "Heading" | "Text" | "Callout" | "Quote" | "Badge" => {
                        obj.insert("text".into(), Value::String(new_text.to_owned()));
                    }
                    "Page" | "Section" => {
                        obj.insert("title".into(), Value::String(new_text.to_owned()));
                    }
                    "Markdown" => {
                        obj.insert("content".into(), Value::String(new_text.to_owned()));
                    }
                    _ => {}
                }
            }
            if let Some(smap) = style_map {
                for (k, v) in smap {
                    let allowed_for_node = match (node_type.as_str(), k.as_str()) {
                        ("Text", "tone" | "size")
                        | ("Heading", "level")
                        | ("Callout" | "Badge" | "Progress", "tone")
                        | ("Icon", "size" | "tone")
                        | ("Grid", "columns" | "gap")
                        | ("Stack", "direction" | "gap" | "align") => true,
                        _ => false,
                    };
                    if allowed_for_node {
                        // Legacy UI option value "md" maps to the canonical Text size "base".
                        if node_type == "Text" && k == "size" && v.as_str() == Some("md") {
                            obj.insert(k.clone(), Value::String("base".to_owned()));
                        } else {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
            if let Some(aid) = asset_id {
                match node_type.as_str() {
                    "Svg" => {
                        if let Some(svg) = asset_svg {
                            obj.insert("content".into(), Value::String(svg.to_owned()));
                        }
                        obj.insert("title".into(), Value::String(format!("图片 {aid}")));
                    }
                    "Markdown" => {
                        let existing = obj
                            .get("content")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_owned();
                        let url = asset_data_url
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("asset://{aid}"));
                        obj.insert(
                            "content".into(),
                            Value::String(format!("{existing}\n![asset]({url})")),
                        );
                    }
                    _ => {}
                }
            }
        }
        let child_ancestor_locked = ancestor_locked || locked_ids.contains(&node_id);
        if let Some(children) = obj.get_mut("children").and_then(|v| v.as_array_mut()) {
            for child in children {
                patch_node(
                    child,
                    targets,
                    text,
                    style_map,
                    asset_id,
                    asset_svg,
                    asset_data_url,
                    locked_ids,
                    child_ancestor_locked,
                    matched,
                )?;
            }
        }
        Ok(())
    }

    if let Some(root) = root_val.get_mut("root") {
        patch_node(
            root,
            &targets,
            patch.text.as_deref(),
            style_map,
            patch.asset_id.as_deref(),
            asset_svg,
            asset_data_url,
            &locked_ids,
            false,
            &mut matched,
        )?;
    }
    if matched == 0 {
        return Err(AppError::not_found("未在 Composition 中找到选中的节点 ID"));
    }
    let serialized = serde_json::to_string_pretty(&root_val)?;
    validate_composition_json(&serialized)?;
    Ok(serialized)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONTHLY_REPORT: &str = include_str!("../tests/fixtures/artifact/monthly_report.json");
    const MONTHLY_REPORT_BAR: &str = include_str!("../tests/fixtures/artifact/monthly_report_bar.json");
    const CHART_ALL_KINDS: &str = include_str!("../tests/fixtures/artifact/chart_all_kinds.json");
    const INVALID_SPECS: &str = include_str!("../tests/fixtures/artifact/invalid_specs.json");

    #[test]
    fn shared_positive_fixtures_validate() {
        validate_composition_json(MONTHLY_REPORT).unwrap();
        validate_composition_json(MONTHLY_REPORT_BAR).unwrap();
        let charts: Vec<Value> = serde_json::from_str(CHART_ALL_KINDS).unwrap();
        assert_eq!(charts.len(), 9);
        for chart in charts {
            validate_chart_json(&serde_json::to_string(&chart).unwrap()).unwrap();
        }
    }

    #[test]
    fn shared_negative_fixtures_are_rejected_with_field_paths() {
        let cases: Vec<Value> = serde_json::from_str(INVALID_SPECS).unwrap();
        assert!(cases.len() >= 10);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let kind = case["kind"].as_str().unwrap();
            let content = serde_json::to_string(&case["content"]).unwrap();
            let res = match kind {
                "chart" => validate_chart_json(&content),
                "composition" => validate_composition_json(&content),
                other => panic!("unexpected fixture kind {other}"),
            };
            assert!(res.is_err(), "expected invalid fixture '{name}' to fail");
        }
    }

    #[test]
    fn enforces_node_depth_chart_limits_and_dangerous_keys() {
        // Depth > 8
        let mut node = serde_json::json!({ "id": "leaf", "type": "Text", "text": "deep" });
        for i in 0..9 {
            node = serde_json::json!({
                "id": format!("sec_{i}"),
                "type": "Section",
                "children": [node]
            });
        }
        let doc = serde_json::json!({
            "schemaVersion": 1,
            "root": { "id": "root", "type": "Page", "children": [node] }
        });
        assert!(validate_composition_json(&doc.to_string()).unwrap_err().message.contains("depth"));

        // > 200 nodes
        let children: Vec<Value> = (0..205)
            .map(|i| serde_json::json!({ "id": format!("t_{i}"), "type": "Text", "text": "x" }))
            .collect();
        let many = serde_json::json!({
            "schemaVersion": 1,
            "root": { "id": "root", "type": "Page", "children": children }
        });
        assert!(validate_composition_json(&many.to_string()).unwrap_err().message.contains("node count"));

        // > 12 charts
        let charts: Vec<Value> = (0..13)
            .map(|i| serde_json::json!({
                "id": format!("c_{i}"),
                "type": "Chart",
                "spec": {
                    "schemaVersion": 1,
                    "kind": "bar",
                    "categories": ["A"],
                    "series": [{ "name": "S", "values": [1] }]
                }
            }))
            .collect();
        let too_many_charts = serde_json::json!({
            "schemaVersion": 1,
            "root": { "id": "root", "type": "Page", "children": charts }
        });
        assert!(validate_composition_json(&too_many_charts.to_string()).unwrap_err().message.contains("chart count"));

        // Dangerous __proto__ key rejected explicitly
        let proto = r#"{"schemaVersion":1,"root":{"id":"r","type":"Page","children":[{"id":"x","type":"Text","text":"ok","__proto__":{"polluted":true}}]}}"#;
        assert!(validate_composition_json(proto).unwrap_err().message.contains("__proto__"));
    }
    fn page_with(children: Value) -> String {
        serde_json::json!({
            "schemaVersion": 1,
            "root": {"id": "root", "type": "Page", "children": children}
        })
        .to_string()
    }

    fn bar_chart() -> Value {
        serde_json::json!({
            "schemaVersion": 1,
            "kind": "bar",
            "categories": ["A"],
            "series": [{"name": "S", "values": [1]}]
        })
    }

    #[test]
    fn parse_and_top_level_validation_errors_are_reported() {
        let mut ctx = Context::new();
        assert!(ctx.record_points(MAX_TOTAL_POINTS + 1, "$.points").is_err());
        assert!(validate_chart_json(&"x".repeat(MAX_ARTIFACT_SPEC_BYTES + 1)).is_err());
        assert!(validate_chart_json("   ").unwrap_err().message.contains("cannot be empty"));
        assert!(validate_chart_json("{not json").unwrap_err().message.contains("invalid JSON syntax"));
        assert!(validate_chart_json("[]").unwrap_err().message.contains("expected JSON object"));
        assert!(validate_chart_json("{}").unwrap_err().message.contains("missing required field"));
        assert!(validate_composition_json(r#"{"schemaVersion":3,"root":{}}"#)
            .unwrap_err()
            .message
            .contains("unsupported schemaVersion"));
        assert!(validate_composition_json(r#"{"schemaVersion":"1","root":{}}"#)
            .unwrap_err()
            .message
            .contains("expected non-negative integer"));
        assert!(validate_composition_json(r#"{"schemaVersion":1,"root":[]}"#)
            .unwrap_err()
            .message
            .contains("$.root: expected JSON object"));
        assert!(validate_composition_json(r#"{"schemaVersion":1,"root":{"id":"r","type":"Section","children":[]}}"#)
            .unwrap_err()
            .message
            .contains("root node must have type"));
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"bar","title":null,"subtitle":null,"unit":null,"showLegend":true,"showZoom":false,"categories":["A"],"series":[{"name":"S","values":[1]}]}"#).is_ok());
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"bar","extra":1,"categories":["A"],"series":[{"name":"S","values":[1]}]}"#)
            .unwrap_err()
            .message
            .contains("unknown property"));
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"bar","showLegend":"yes","categories":["A"],"series":[{"name":"S","values":[1]}]}"#)
            .unwrap_err()
            .message
            .contains("expected boolean"));
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"","categories":["A"],"series":[{"name":"S","values":[1]}]}"#)
            .unwrap_err()
            .message
            .contains("string must not be empty"));
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"bar","title":"a\u0000b","categories":["A"],"series":[{"name":"S","values":[1]}]}"#)
            .unwrap_err()
            .message
            .contains("null byte"));
        let long_title = "字".repeat(121);
        let long_chart = serde_json::json!({"schemaVersion":1,"kind":"bar","title":long_title,"categories":["A"],"series":[{"name":"S","values":[1]}]});
        assert!(validate_chart_json(&long_chart.to_string())
            .unwrap_err()
            .message
            .contains("exceeds 120 characters"));
    }

    #[test]
    fn bar_and_pie_chart_validation_covers_boundaries() {
        let mut empty_categories = bar_chart();
        empty_categories["categories"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_categories.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_categories = bar_chart();
        too_many_categories["categories"] = serde_json::json!(vec!["x"; MAX_CATEGORIES + 1]);
        assert!(validate_chart_json(&too_many_categories.to_string()).is_err());
        let mut bad_categories = bar_chart();
        bad_categories["categories"] = serde_json::json!("not-array");
        assert!(validate_chart_json(&bad_categories.to_string())
            .unwrap_err()
            .message
            .contains("expected JSON array"));
        let mut empty_series = bar_chart();
        empty_series["series"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_series.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_series = bar_chart();
        too_many_series["series"] = serde_json::json!(vec![serde_json::json!({"name":"S","values":[1]}); MAX_SERIES + 1]);
        assert!(validate_chart_json(&too_many_series.to_string()).is_err());
        let mut bad_series_item = bar_chart();
        bad_series_item["series"] = serde_json::json!(["oops"]);
        assert!(validate_chart_json(&bad_series_item.to_string())
            .unwrap_err()
            .message
            .contains("expected JSON object"));
        let mut bad_values = bar_chart();
        bad_values["series"][0]["values"] = serde_json::json!([1, 2]);
        assert!(validate_chart_json(&bad_values.to_string())
            .unwrap_err()
            .message
            .contains("expected 1 items to match categories"));
        let mut non_numeric = bar_chart();
        non_numeric["series"][0]["values"] = serde_json::json!(["x"]);
        assert!(validate_chart_json(&non_numeric.to_string())
            .unwrap_err()
            .message
            .contains("expected finite number"));
        let mut null_value = bar_chart();
        null_value["series"][0]["values"] = serde_json::json!([null]);
        assert!(validate_chart_json(&null_value.to_string()).is_ok());

        let pie = serde_json::json!({
            "schemaVersion": 1,
            "kind": "pie",
            "data": [{"name": "A", "value": 1.5}]
        });
        validate_chart_json(&pie.to_string()).unwrap();
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"pie"}"#)
            .unwrap_err()
            .message
            .contains("missing required field"));
        let mut empty_pie = pie.clone();
        empty_pie["data"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_pie.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_pie = pie.clone();
        too_many_pie["data"] = serde_json::json!(vec![serde_json::json!({"name":"A","value":1}); MAX_PIE_ITEMS + 1]);
        assert!(validate_chart_json(&too_many_pie.to_string()).is_err());
        let mut bad_pie_item = pie.clone();
        bad_pie_item["data"] = serde_json::json!(["x"]);
        assert!(validate_chart_json(&bad_pie_item.to_string()).is_err());
        let mut negative_pie = pie.clone();
        negative_pie["data"][0]["value"] = serde_json::json!(-1);
        assert!(validate_chart_json(&negative_pie.to_string())
            .unwrap_err()
            .message
            .contains("must be >= 0"));
        let mut bad_pie_value = pie.clone();
        bad_pie_value["data"][0]["value"] = serde_json::json!("x");
        assert!(validate_chart_json(&bad_pie_value.to_string()).is_err());
    }

    #[test]
    fn scatter_radar_and_heatmap_chart_validation_covers_boundaries() {
        let scatter = serde_json::json!({
            "schemaVersion": 1,
            "kind": "scatter",
            "xAxisLabel": "X",
            "yAxisLabel": null,
            "series": [{"name": "S", "points": [[1.0, 2.0]]}]
        });
        validate_chart_json(&scatter.to_string()).unwrap();
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"scatter"}"#)
            .unwrap_err()
            .message
            .contains("missing required field"));
        let mut empty_scatter_series = scatter.clone();
        empty_scatter_series["series"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_scatter_series.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_scatter = scatter.clone();
        too_many_scatter["series"] = serde_json::json!(vec![serde_json::json!({"name":"S","points":[[1,2]]}); MAX_SERIES + 1]);
        assert!(validate_chart_json(&too_many_scatter.to_string()).is_err());
        let mut bad_series = scatter.clone();
        bad_series["series"] = serde_json::json!(["x"]);
        assert!(validate_chart_json(&bad_series.to_string()).is_err());
        let mut empty_points = scatter.clone();
        empty_points["series"][0]["points"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_points.to_string())
            .unwrap_err()
            .message
            .contains("must contain at least 1 point"));
        let mut bad_pair = scatter.clone();
        bad_pair["series"][0]["points"] = serde_json::json!([[1]]);
        assert!(validate_chart_json(&bad_pair.to_string())
            .unwrap_err()
            .message
            .contains("expected [x, y] coordinate pair"));
        let mut bad_point_value = scatter.clone();
        bad_point_value["series"][0]["points"] = serde_json::json!([["x", 1]]);
        assert!(validate_chart_json(&bad_point_value.to_string()).is_err());
        let mut point_not_array = scatter.clone();
        point_not_array["series"][0]["points"] = serde_json::json!([1]);
        assert!(validate_chart_json(&point_not_array.to_string()).is_err());

        let radar = serde_json::json!({
            "schemaVersion": 1,
            "kind": "radar",
            "indicators": [
                {"name": "A", "max": 10},
                {"name": "B", "max": 10},
                {"name": "C", "max": 10}
            ],
            "series": [{"name": "S", "values": [1, 2, 3]}]
        });
        validate_chart_json(&radar.to_string()).unwrap();
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"radar"}"#)
            .unwrap_err()
            .message
            .contains("missing required field"));
        let mut few_radar = radar.clone();
        few_radar["indicators"] = serde_json::json!([{"name":"A","max":1}]);
        assert!(validate_chart_json(&few_radar.to_string())
            .unwrap_err()
            .message
            .contains("must contain 3 to"));
        let mut bad_indicator = radar.clone();
        bad_indicator["indicators"] = serde_json::json!(["x", "y", "z"]);
        assert!(validate_chart_json(&bad_indicator.to_string()).is_err());
        let mut zero_max = radar.clone();
        zero_max["indicators"][0]["max"] = serde_json::json!(0);
        assert!(validate_chart_json(&zero_max.to_string())
            .unwrap_err()
            .message
            .contains("indicator max must be > 0"));
        let mut empty_radar_series = radar.clone();
        empty_radar_series["series"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_radar_series.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_radar_series = radar.clone();
        too_many_radar_series["series"] = serde_json::json!(vec![serde_json::json!({"name":"S","values":[1,2,3]}); MAX_RADAR_SERIES + 1]);
        assert!(validate_chart_json(&too_many_radar_series.to_string()).is_err());
        let mut bad_radar_values = radar.clone();
        bad_radar_values["series"][0]["values"] = serde_json::json!([1, 2]);
        assert!(validate_chart_json(&bad_radar_values.to_string())
            .unwrap_err()
            .message
            .contains("expected 3 values to match indicators"));
        let mut negative_radar = radar.clone();
        negative_radar["series"][0]["values"] = serde_json::json!([1, -2, 3]);
        assert!(validate_chart_json(&negative_radar.to_string())
            .unwrap_err()
            .message
            .contains("radar value must be >= 0"));
        let mut bad_radar_series_item = radar.clone();
        bad_radar_series_item["series"] = serde_json::json!(["x"]);
        assert!(validate_chart_json(&bad_radar_series_item.to_string()).is_err());

        let heatmap = serde_json::json!({
            "schemaVersion": 1,
            "kind": "heatmap",
            "xCategories": ["A", "B"],
            "yCategories": ["C"],
            "values": [[0, 0, 1.5], [1, 0, null]]
        });
        validate_chart_json(&heatmap.to_string()).unwrap();
        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"heatmap"}"#)
            .unwrap_err()
            .message
            .contains("missing required field"));
        let mut empty_x = heatmap.clone();
        empty_x["xCategories"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_x.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_x = heatmap.clone();
        too_many_x["xCategories"] = serde_json::json!(vec!["x"; MAX_HEATMAP_AXIS + 1]);
        assert!(validate_chart_json(&too_many_x.to_string()).is_err());
        let mut empty_y = heatmap.clone();
        empty_y["yCategories"] = serde_json::json!([]);
        assert!(validate_chart_json(&empty_y.to_string())
            .unwrap_err()
            .message
            .contains("must contain 1 to"));
        let mut too_many_y = heatmap.clone();
        too_many_y["yCategories"] = serde_json::json!(vec!["y"; MAX_HEATMAP_AXIS + 1]);
        assert!(validate_chart_json(&too_many_y.to_string()).is_err());
        let mut bad_triple = heatmap.clone();
        bad_triple["values"] = serde_json::json!([[0, 0]]);
        assert!(validate_chart_json(&bad_triple.to_string())
            .unwrap_err()
            .message
            .contains("expected [xIndex, yIndex, value] triple"));
        let mut bad_x_index = heatmap.clone();
        bad_x_index["values"] = serde_json::json!([["x", 0, 1]]);
        assert!(validate_chart_json(&bad_x_index.to_string())
            .unwrap_err()
            .message
            .contains("expected non-negative integer"));
        let mut bad_y_index = heatmap.clone();
        bad_y_index["values"] = serde_json::json!([[0, -1, 1]]);
        assert!(validate_chart_json(&bad_y_index.to_string())
            .unwrap_err()
            .message
            .contains("expected non-negative integer"));
        let mut x_oob = heatmap.clone();
        x_oob["values"] = serde_json::json!([[5, 0, 1]]);
        assert!(validate_chart_json(&x_oob.to_string())
            .unwrap_err()
            .message
            .contains("x index out of bounds"));
        let mut y_oob = heatmap.clone();
        y_oob["values"] = serde_json::json!([[0, 5, 1]]);
        assert!(validate_chart_json(&y_oob.to_string())
            .unwrap_err()
            .message
            .contains("y index out of bounds"));
        let mut bad_value = heatmap.clone();
        bad_value["values"] = serde_json::json!([[0, 0, "x"]]);
        assert!(validate_chart_json(&bad_value.to_string()).is_err());
        let mut bad_triple_item = heatmap.clone();
        bad_triple_item["values"] = serde_json::json!([1]);
        assert!(validate_chart_json(&bad_triple_item.to_string()).is_err());

        assert!(validate_chart_json(r#"{"schemaVersion":1,"kind":"bubble"}"#)
            .unwrap_err()
            .message
            .contains("unsupported chart kind"));
    }

    #[test]
    fn composition_validates_every_component_type_and_positive_value_shapes() {
        let bar_spec = bar_chart();
        let nodes: Vec<Value> = vec![
            serde_json::json!({"id": "grid", "type": "Grid", "columns": 2, "gap": "md", "children": []}),
            serde_json::json!({"id": "stack", "type": "Stack", "direction": "horizontal", "gap": "sm", "align": "center", "children": []}),
            serde_json::json!({"id": "divider", "type": "Divider", "label": "Break"}),
            serde_json::json!({"id": "heading", "type": "Heading", "text": "Title", "level": 3}),
            serde_json::json!({"id": "text", "type": "Text", "text": "Body", "tone": "accent", "size": "lg"}),
            serde_json::json!({"id": "html", "type": "Html", "content": "<p>x</p>"}),
            serde_json::json!({"id": "chat", "type": "Chat", "title": "Ask"}),
            serde_json::json!({"id": "snap", "type": "ChatSnapshot", "messages": [
                {"role": "user", "text": "q"},
                {"role": "assistant", "text": "a"}
            ]}),
            serde_json::json!({"id": "md", "type": "Markdown", "content": "# hi"}),
            serde_json::json!({"id": "callout", "type": "Callout", "tone": "info", "title": "T", "text": "X", "icon": "check-circle"}),
            serde_json::json!({"id": "quote", "type": "Quote", "text": "Q", "author": "A"}),
            serde_json::json!({"id": "code", "type": "Code", "code": "fn main(){}", "language": "rust", "title": "main"}),
            serde_json::json!({"id": "icon", "type": "Icon", "name": "star", "label": "星", "size": "md", "tone": "accent"}),
            serde_json::json!({"id": "badge", "type": "Badge", "text": "New", "tone": "success", "icon": "star"}),
            serde_json::json!({"id": "list", "type": "List", "ordered": true, "items": ["a", {"text": "b", "icon": "star", "detail": "d"}]}),
            serde_json::json!({"id": "timeline", "type": "Timeline", "items": [
                {"time": "09:00", "title": "Kickoff", "description": "D", "status": "done", "icon": "star"}
            ]}),
            serde_json::json!({"id": "steps", "type": "Steps", "items": [
                {"title": "Step", "description": "D", "status": "done"}
            ]}),
            serde_json::json!({"id": "metric", "type": "Metric", "label": "MRR", "value": "10k", "unit": "元", "delta": "+1", "deltaTone": "positive", "description": "D", "icon": "star"}),
            serde_json::json!({"id": "progress", "type": "Progress", "label": "Done", "value": 50, "max": 100, "unit": "%", "tone": "accent", "showValue": true}),
            serde_json::json!({"id": "table", "type": "Table", "caption": "C", "columns": [
                {"key": "a", "label": "A", "align": "left"},
                {"key": "b", "label": "B", "align": "right"}
            ], "rows": [
                {"a": "x", "b": 1},
                {"a": true, "b": null},
                {"a": 2.5, "b": "y"}
            ]}),
            serde_json::json!({"id": "chart", "type": "Chart", "spec": bar_spec}),
            serde_json::json!({"id": "svg", "type": "Svg", "content": "<svg viewBox=\"0 0 10 10\"></svg>", "title": "Vec", "height": 120}),
        ];
        let composition = serde_json::json!({
            "schemaVersion": 1,
            "root": {
                "id": "root",
                "type": "Page",
                "title": "Report",
                "subtitle": "Sub",
                "children": [
                    {"id": "sec", "type": "Section", "title": "S", "description": "D", "children": nodes}
                ]
            }
        });
        validate_composition_json(&composition.to_string()).unwrap();
    }
    #[test]
    fn composition_rejects_invalid_component_fields_and_boundaries() {
        let invalid_cases: Vec<(String, &str)> = vec![
            (page_with(serde_json::json!([{"id": "bad id", "type": "Text", "text": "x"}])), "id must contain only"),
            (page_with(serde_json::json!([
                {"id": "dup", "type": "Text", "text": "x"},
                {"id": "dup", "type": "Text", "text": "y"}
            ])), "duplicate node id"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Section"}])), "missing required field"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Section", "children": "bad"}])), "expected JSON array"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Grid", "columns": 5, "children": []}])), "must be an integer between 1 and 4"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Grid", "columns": 1, "gap": "huge", "children": []}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Stack", "direction": "diagonal", "children": []}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Stack", "align": "baseline", "children": []}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Divider", "label": 5}])), "expected string"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Heading", "text": "T", "level": "1"}])), "must be 1, 2, 3, or 4"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Heading", "text": "T", "level": 5}])), "must be 1, 2, 3, or 4"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Text", "text": "T", "tone": "loud"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Text", "text": "T", "size": "huge"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Html", "content": ""}])), "string must not be empty"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Chat", "title": ""}])), "string must not be empty"),
            (page_with(serde_json::json!([{"id": "n1", "type": "ChatSnapshot"}])), "missing required field"),
            (page_with(serde_json::json!([{"id": "n1", "type": "ChatSnapshot", "messages": []}])), "invalid message count"),
            (page_with(serde_json::json!([{"id": "n1", "type": "ChatSnapshot", "messages": ["x"]}])), "expected JSON object"),
            (page_with(serde_json::json!([{"id": "n1", "type": "ChatSnapshot", "messages": [{"role": "system", "text": "x"}]}])), "invalid role"),
            (page_with(serde_json::json!([{"id": "n1", "type": "ChatSnapshot", "messages": [{"role": "user", "text": "x", "extra": 1}]}])), "unknown property"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Markdown", "content": ""}])), "string must not be empty"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Callout", "text": "X", "tone": "loud"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Callout", "text": "X", "icon": "BadIcon"}])), "icon key must contain"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Quote", "text": "Q", "author": 1}])), "expected string"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Code", "code": "x", "language": 1}])), "expected string"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Icon", "name": "Star"}])), "icon name must contain"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Icon", "name": "star", "size": "xl"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Badge", "text": "B", "icon": "Bad"}])), "icon key must contain"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Badge", "text": "B", "tone": "loud"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "List"}])), "missing required field"),
            (page_with(serde_json::json!([{"id": "n1", "type": "List", "items": []}])), "must contain 1 to"),
            (page_with(serde_json::json!([{"id": "n1", "type": "List", "items": [1]}])), "expected JSON object"),
            (page_with(serde_json::json!([{"id": "n1", "type": "List", "items": [{"text": "x", "icon": "BAD"}]}])), "icon key must contain"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Timeline"}])), "missing required field"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Timeline", "items": []}])), "must contain 1 to"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Timeline", "items": [1]}])), "expected JSON object"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Timeline", "items": [{"time": "t", "title": "x", "status": "bad"}]}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Timeline", "items": [{"time": "t", "title": "x", "icon": "BAD"}]}])), "icon key must contain"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Steps"}])), "missing required field"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Steps", "items": []}])), "must contain 1 to 24 steps"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Steps", "items": [1]}])), "expected JSON object"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Steps", "items": [{"title": "x", "status": "bad"}]}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Metric", "label": "L", "value": "v", "deltaTone": "bad"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Metric", "label": "L", "value": "v", "icon": "BAD"}])), "icon key must contain"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Metric", "label": "L", "value": {}}])), "expected finite number"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Progress", "label": "L", "value": -1}])), "progress value must be >= 0"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Progress", "label": "L", "value": 1, "max": 0}])), "progress max must be > 0"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Progress", "label": "L", "value": 1, "tone": "bad"}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table"}])), "missing required field"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [], "rows": []}])), "must contain 1 to"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": ["x"], "rows": []}])), "expected JSON object"),

            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [{"key": "__proto__", "label": "A"}], "rows": []}])), "forbidden column key"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [{"key": "a", "label": "A"}, {"key": "a", "label": "B"}], "rows": []}])), "duplicate column key"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [{"key": "a", "label": "A", "align": "justify"}], "rows": []}])), "must be one of"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [{"key": "a", "label": "A"}], "rows": [{"b": 1}]}])), "unknown column key"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [{"key": "a", "label": "A"}], "rows": [{"__proto__": 1}]}])), "forbidden key"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Table", "columns": [{"key": "a", "label": "A"}], "rows": [{"a": [1]}]}])), "cell must be string"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Chart", "spec": {"schemaVersion": 1, "kind": "bubble"}}])), "unsupported chart kind"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Svg", "content": "<div>x</div>"}])), "expected <svg> root element"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Svg", "content": "<svg></svg>", "height": 10}])), "height must be between 40 and 1600"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Svg", "content": "<svg></svg>", "height": "tall"}])), "expected finite number"),
            (page_with(serde_json::json!([{"id": "n1", "type": "Unknown"}])), "unsupported component type"),
        ];
        for (doc, needle) in invalid_cases {
            let err = validate_composition_json(&doc).unwrap_err();
            assert!(
                err.message.contains(needle),
                "expected message to contain {needle:?}, got {}",
                err.message
            );
        }
        // Row and column count upper bounds.
        let columns: Vec<Value> = (0..(MAX_TABLE_COLS + 1))
            .map(|i| serde_json::json!({"key": format!("c{i}"), "label": "C"}))
            .collect();
        let too_many_cols = page_with(serde_json::json!([{"id": "t", "type": "Table", "columns": columns, "rows": []}]));
        assert!(validate_composition_json(&too_many_cols).is_err());
        let rows: Vec<Value> = (0..(MAX_TABLE_ROWS + 1)).map(|_| serde_json::json!({"a": "x"})).collect();
        let too_many_rows = page_with(serde_json::json!([{"id": "t", "type": "Table", "columns": [{"key": "a", "label": "A"}], "rows": rows}]));
        assert!(validate_composition_json(&too_many_rows).unwrap_err().message.contains("must contain at most 500 rows"));
        let long_cell = page_with(serde_json::json!([{"id": "t", "type": "Table", "columns": [{"key": "a", "label": "A"}], "rows": [{"a": "字".repeat(501)}]}]));
        assert!(validate_composition_json(&long_cell).unwrap_err().message.contains("cell exceeds 500"));
        // SVG byte-size cap with fewer characters.
        let big_svg = format!("<svg>{}</svg>", "界".repeat(180_000));
        let huge_svg = page_with(serde_json::json!([{"id": "s", "type": "Svg", "content": big_svg}]));
        assert!(validate_composition_json(&huge_svg).unwrap_err().message.contains("SVG exceeds 512 KiB"));
        // Snapshot row upper bound.
        let messages: Vec<Value> = (0..101).map(|_| serde_json::json!({"role": "user", "text": "x"})).collect();
        let too_many_messages = page_with(serde_json::json!([{"id": "s", "type": "ChatSnapshot", "messages": messages}]));
        assert!(validate_composition_json(&too_many_messages).unwrap_err().message.contains("invalid message count"));
        let too_many_list = page_with(serde_json::json!([{"id": "l", "type": "List", "items": vec!["x"; MAX_LIST_ITEMS + 1]}]));
        assert!(validate_composition_json(&too_many_list).is_err());
    }
}

#[cfg(test)]
mod c01 {
    use super::*;

    #[test]
    fn regression_composition_rejects_unknown_style_or_dangerous_keys() {
        let bad = r#"{"schemaVersion":1,"root":{"id":"r","type":"Page","children":[{"id":"t1","type":"Text","text":"hi","onclick":"alert(1)"}]}}"#;
        assert!(validate_composition_json(bad).is_err());
    }

    #[test]
    fn gap_composition_visual_patch_supports_multi_node_text_style_and_asset_patch() {
        let doc = r#"{"schemaVersion":1,"root":{"id":"page-1","type":"Page","children":[{"id":"t1","type":"Text","text":"旧标题"},{"id":"t2","type":"Text","text":"保持不变"}]}}"#;
        let patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["t1".into()],
            text: Some("新标题".into()),
            style_patch: Some(serde_json::json!({"tone": "accent", "size": "lg"})),
            asset_id: None,
        };
        let patched = apply_visual_patch(doc, &patch).unwrap();
        let v: serde_json::Value = serde_json::from_str(&patched).unwrap();
        assert_eq!(v["root"]["children"][0]["text"], "新标题");
        assert_eq!(v["root"]["children"][0]["tone"], "accent");
        assert_eq!(v["root"]["children"][0]["size"], "lg");
        assert_eq!(v["root"]["children"][1]["text"], "保持不变");
        assert!(v["root"]["children"][1].get("tone").is_none());

        // Reject forbidden style/event keys
        let bad_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["t1".into()],
            text: None,
            style_patch: Some(serde_json::json!({"onclick": "alert(1)"})),
            asset_id: None,
        };
        assert!(apply_visual_patch(doc, &bad_patch).is_err());
    }

    #[test]
    fn q02r5_07_v2_visual_patch_writes_markdown_content_and_resolves_layout_grid_stack_targets() {
        let doc = r#"{
          "schemaVersion": 2,
          "components": {
            "01950000-0000-7000-8000-000000000001": {"name": "Intro", "type": "Markdown", "props": {"content": "Old"}},
            "01950000-0000-7000-8000-000000000002": {"name": "CellA", "type": "Text", "props": {"text": "A"}},
            "01950000-0000-7000-8000-000000000003": {"name": "CellB", "type": "Text", "props": {"text": "B"}}
          },
          "layout": {
            "id": "page", "type": "Page", "children": [
              {"id": "main-grid", "type": "Grid", "columns": 2, "gap": "md", "children": [{"ref": "01950000-0000-7000-8000-000000000002"}]},
              {"id": "main-stack", "type": "Stack", "direction": "vertical", "gap": "md", "children": [{"ref": "01950000-0000-7000-8000-000000000003"}, {"ref": "01950000-0000-7000-8000-000000000001"}]}
            ]
          },
          "tray": []
        }"#;
        validate_composition_json(doc).unwrap();

        // Markdown must be patched via `props.content` (the schema rejects `props.text`).
        let md_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["01950000-0000-7000-8000-000000000001".into()],
            text: Some("New Markdown".into()),
            style_patch: None,
            asset_id: None,
        };
        let after_md = apply_visual_patch(doc, &md_patch).unwrap();
        let parsed: Value = serde_json::from_str(&after_md).unwrap();
        assert_eq!(
            parsed["components"]["01950000-0000-7000-8000-000000000001"]["props"]["content"],
            "New Markdown"
        );
        assert!(parsed["components"]["01950000-0000-7000-8000-000000000001"]["props"]
            .get("text")
            .is_none());
        validate_composition_json(&after_md).unwrap();

        // Grid/Stack are layout containers (not in `components`), yet style targets must resolve.
        let grid_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["main-grid".into()],
            text: None,
            style_patch: Some(serde_json::json!({"columns": 3, "gap": "lg"})),
            asset_id: None,
        };
        let after_grid = apply_visual_patch(&after_md, &grid_patch).unwrap();
        let parsed: Value = serde_json::from_str(&after_grid).unwrap();
        assert_eq!(parsed["layout"]["children"][0]["columns"], 3);
        assert_eq!(parsed["layout"]["children"][0]["gap"], "lg");
        validate_composition_json(&after_grid).unwrap();

        let stack_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["main-stack".into()],
            text: None,
            style_patch: Some(serde_json::json!({"direction": "horizontal", "gap": "sm", "align": "center"})),
            asset_id: None,
        };
        let after_stack = apply_visual_patch(&after_grid, &stack_patch).unwrap();
        let parsed: Value = serde_json::from_str(&after_stack).unwrap();
        assert_eq!(parsed["layout"]["children"][1]["direction"], "horizontal");
        assert_eq!(parsed["layout"]["children"][1]["gap"], "sm");
        assert_eq!(parsed["layout"]["children"][1]["align"], "center");
        validate_composition_json(&after_stack).unwrap();

        // Invalid/unapplicable targets are rejected clearly instead of silently no-oping.
        let unknown_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["missing-node".into()],
            text: Some("x".into()),
            style_patch: None,
            asset_id: None,
        };
        assert!(apply_visual_patch(doc, &unknown_patch).is_err());
        let unsupported_asset = crate::contract::CompositionVisualPatch {
            node_ids: vec!["01950000-0000-7000-8000-000000000002".into()],
            text: None,
            style_patch: None,
            asset_id: Some("asset-1".into()),
        };
        assert!(apply_visual_patch(doc, &unsupported_asset).is_err());
    }

    #[test]
    fn q02r2_09_c01_visual_patch_enforces_locks_maps_md_and_embeds_real_assets() {
        let doc = r##"{"schemaVersion":1,"root":{"id":"page-1","type":"Page","children":[{"id":"locked-t","type":"Text","text":"locked","locked":true},{"id":"locked-list","type":"Stack","children":[{"id":"child-t","type":"Text","text":"child"}]},{"id":"t1","type":"Text","text":"old","size":"sm"},{"id":"svg-1","type":"Svg","content":"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>"},{"id":"md-1","type":"Markdown","content":"# title"}]},"_lockedNodeIds":["locked-list"]}"##;
        let locked_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["locked-t".into()],
            text: Some("hack".into()),
            style_patch: Some(serde_json::json!({"tone": "danger"})),
            asset_id: None,
        };
        assert!(apply_visual_patch(doc, &locked_patch).is_err());
        let child_of_locked = crate::contract::CompositionVisualPatch {
            node_ids: vec!["child-t".into()],
            text: Some("hack".into()),
            style_patch: None,
            asset_id: None,
        };
        assert!(
            apply_visual_patch(doc, &child_of_locked).is_err(),
            "child under a locked ancestor must reject visual patches"
        );

        // Legacy "md" style option normalizes to canonical "base" and re-validates.
        let md_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["t1".into()],
            text: None,
            style_patch: Some(serde_json::json!({"size": "md"})),
            asset_id: None,
        };
        let v2 = apply_visual_patch(doc, &md_patch).unwrap();
        let v2_json: serde_json::Value = serde_json::from_str(&v2).unwrap();
        assert_eq!(v2_json["root"]["children"][2]["size"], "base");

        // Applying a second patch on the resulting v2 content works and embeds resolved assets.
        let real_svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"4\"/></svg>";
        let data_url = "data:image/png;base64,iVBORw0KGgo=";
        let asset_patch = crate::contract::CompositionVisualPatch {
            node_ids: vec!["svg-1".into(), "md-1".into()],
            text: None,
            style_patch: None,
            asset_id: Some("asset-pic".into()),
        };
        let v3 = apply_visual_patch_with_assets(
            &v2,
            &asset_patch,
            Some(real_svg),
            Some(data_url),
        )
        .unwrap();
        let v3_json: serde_json::Value = serde_json::from_str(&v3).unwrap();
        assert_eq!(v3_json["root"]["children"][3]["content"], real_svg);
        assert!(v3_json["root"]["children"][3]["title"]
            .as_str()
            .unwrap()
            .contains("asset-pic"));
        assert!(v3_json["root"]["children"][4]["content"]
            .as_str()
            .unwrap()
            .contains(data_url));
        validate_composition_json(&v3).unwrap();
    }
}

#[cfg(test)]
mod f07 {
    use crate::repo::test_conn;

    #[test]
    fn gap_custom_artifact_types_declarative_registry_table() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='custom_artifact_types')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RF07 gap: 缺少 custom_artifact_types 声明式自定义作品类型注册表（拒绝可执行代码、卸载后保留原始数据只读）"
        );
    }
}

#[cfg(test)]
mod coverage_extra {
    use super::*;
    use crate::contract::CompositionVisualPatch;

    fn page_with(children: Value) -> String {
        serde_json::json!({
            "schemaVersion": 1,
            "root": {"id": "root", "type": "Page", "children": children}
        })
        .to_string()
    }

    fn patch(
        node_ids: Vec<&str>,
        text: Option<&str>,
        style_patch: Option<Value>,
        asset_id: Option<&str>,
    ) -> CompositionVisualPatch {
        CompositionVisualPatch {
            node_ids: node_ids.into_iter().map(str::to_owned).collect(),
            text: text.map(str::to_owned),
            style_patch,
            asset_id: asset_id.map(str::to_owned),
        }
    }

    #[test]
    fn validation_covers_dangerous_keys_rect_locked_ids_and_nonfinite_edges() {
        let top_proto = r#"{"__proto__":1,"schemaVersion":1,"root":{"id":"r","type":"Page","children":[]}}"#;
        assert!(validate_composition_json(top_proto)
            .unwrap_err()
            .message
            .contains("forbidden object key"));
        let chart_proto = r#"{"__proto__":1,"schemaVersion":1,"kind":"bar","categories":["A"],"series":[{"name":"S","values":[1]}]}"#;
        assert!(validate_chart_json(chart_proto)
            .unwrap_err()
            .message
            .contains("forbidden object key"));

        let rect_oob = page_with(serde_json::json!([{
            "id": "n", "type": "Text", "text": "x",
            "rect": {"x": 2_000_000.0, "y": 0, "width": 10, "height": 10}
        }]));
        assert!(validate_composition_json(&rect_oob)
            .unwrap_err()
            .message
            .contains("rect coordinate must be within"));
        let rect_zero = page_with(serde_json::json!([{
            "id": "n", "type": "Text", "text": "x",
            "rect": {"x": 0, "y": 0, "width": 0, "height": 10}
        }]));
        assert!(validate_composition_json(&rect_zero)
            .unwrap_err()
            .message
            .contains("rect width and height must be greater than 0"));

        let many_locked: Vec<Value> = (0..=MAX_NODES)
            .map(|i| Value::String(format!("id{i}")))
            .collect();
        let too_many = serde_json::json!({
            "schemaVersion": 1, "_lockedNodeIds": many_locked,
            "root": {"id": "r", "type": "Page", "children": []}
        });
        assert!(validate_composition_json(&too_many.to_string())
            .unwrap_err()
            .message
            .contains("at most"));
        let non_string = r#"{"schemaVersion":1,"_lockedNodeIds":[1],"root":{"id":"r","type":"Page","children":[]}}"#;
        assert!(validate_composition_json(non_string)
            .unwrap_err()
            .message
            .contains("locked node id must be a string"));
        let duplicate = r#"{"schemaVersion":1,"_lockedNodeIds":["a","a"],"root":{"id":"r","type":"Page","children":[]}}"#;
        assert!(validate_composition_json(duplicate)
            .unwrap_err()
            .message
            .contains("duplicate locked node id"));
        let invalid_id = r#"{"schemaVersion":1,"_lockedNodeIds":["bad id"],"root":{"id":"r","type":"Page","children":[]}}"#;
        assert!(validate_composition_json(invalid_id).is_err());

        let locked_non_bool = page_with(serde_json::json!([{
            "id": "n", "type": "Text", "text": "x", "locked": "yes"
        }]));
        assert!(validate_composition_json(&locked_non_bool)
            .unwrap_err()
            .message
            .contains("must be a boolean"));
        let heading_no_level = page_with(serde_json::json!([{
            "id": "h", "type": "Heading", "text": "T"
        }]));
        validate_composition_json(&heading_no_level).unwrap();

        assert!(require_finite_f64(&serde_json::json!(1.5), "$.x").is_ok());
        assert!(require_finite_f64(&serde_json::json!("x"), "$.x")
            .unwrap_err()
            .message
            .contains("expected finite number"));
        let finite_num = serde_json::Number::from_f64(1.0).unwrap();
        assert!(require_finite_f64(&Value::Number(finite_num), "$.x").is_ok());
    }

    #[test]
    fn chart_array_type_errors_cover_all_kinds() {
        let cases = [
            r#"{"schemaVersion":1,"kind":"bar","categories":["A"],"series":"bad"}"#,
            r#"{"schemaVersion":1,"kind":"bar","categories":["A"],"series":[{"name":"S","values":"bad"}]}"#,
            r#"{"schemaVersion":1,"kind":"pie","data":"bad"}"#,
            r#"{"schemaVersion":1,"kind":"scatter","series":"bad"}"#,
            r#"{"schemaVersion":1,"kind":"scatter","series":[{"name":"S","points":"bad"}]}"#,
            r#"{"schemaVersion":1,"kind":"radar","indicators":"bad"}"#,
            r#"{"schemaVersion":1,"kind":"radar","indicators":[{"name":"A","max":1},{"name":"B","max":1},{"name":"C","max":1}],"series":"bad"}"#,
            r#"{"schemaVersion":1,"kind":"radar","indicators":[{"name":"A","max":1},{"name":"B","max":1},{"name":"C","max":1}],"series":[{"name":"S","values":"bad"}]}"#,
            r#"{"schemaVersion":1,"kind":"heatmap","xCategories":"bad","yCategories":["A"]}"#,
            r#"{"schemaVersion":1,"kind":"heatmap","xCategories":["A"],"yCategories":"bad"}"#,
            r#"{"schemaVersion":1,"kind":"heatmap","xCategories":["A"],"yCategories":["B"],"values":"bad"}"#,
        ];
        for case in cases {
            let err = validate_chart_json(case).unwrap_err();
            assert!(err.message.contains("expected JSON array"), "{case}: {}", err.message);
        }
    }

    #[test]
    fn visual_patch_argument_validation_errors() {
        let doc = page_with(serde_json::json!([{"id": "t", "type": "Text", "text": "x"}]));
        let err = apply_visual_patch(&doc, &patch(vec![], Some("x"), None, None)).unwrap_err();
        assert!(err.message.contains("至少选择一个节点"));
        let err = apply_visual_patch(
            &doc,
            &patch(vec!["t"], None, Some(serde_json::json!("not-object")), None),
        )
        .unwrap_err();
        assert!(err.message.contains("stylePatch 必须是 JSON 对象"));
        for bad_asset in ["", "   ", "../x", "a/b", "a\\b"] {
            let err = apply_visual_patch(&doc, &patch(vec!["t"], None, None, Some(bad_asset)))
                .unwrap_err();
            assert!(err.message.contains("非法的图片资源标识"), "asset {bad_asset}");
        }
        let err = apply_visual_patch(
            "{not json",
            &patch(vec!["t"], Some("x"), None, None),
        )
        .unwrap_err();
        assert!(err.message.contains("Composition JSON 解析失败"));
    }

    #[test]
    fn v2_visual_patch_covers_locks_props_text_styles_assets_and_containers() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"2\" height=\"2\"/></svg>";
        let data_url = "data:image/png;base64,AAAA";
        let component_id = "01950000-0000-7000-8000-000000000001";
        let svg_id = "01950000-0000-7000-8000-000000000002";
        let md_id = "01950000-0000-7000-8000-000000000003";
        let missing_props_id = "01950000-0000-7000-8000-000000000004";

        let doc = serde_json::json!({
            "schemaVersion": 2,
            "components": {
                component_id: {"name": "Text", "type": "Text", "props": {"text": "Old", "size": "sm"}},
                svg_id: {"name": "Svg", "type": "Svg", "props": {"content": svg}},
                md_id: {"name": "Md", "type": "Markdown", "props": {"content": "# Hi"}}
            },
            "layout": {
                "id": "page", "type": "Page", "children": [
                    {"ref": component_id},
                    {"ref": svg_id},
                    {"ref": md_id},
                    {"id": "grid", "type": "Grid", "columns": 2, "gap": "md", "children": []}
                ]
            },
            "tray": [],
            "_lockedNodeIds": ["locked-node"]
        })
        .to_string();

        let locked = apply_visual_patch(&doc, &patch(vec!["locked-node"], Some("x"), None, None))
            .unwrap_err();
        assert!(locked.message.contains("已锁定"));

        let broken_doc = serde_json::json!({
            "schemaVersion": 2,
            "components": {
                missing_props_id: {"name": "Broken", "type": "Text"}
            },
            "layout": {"id": "page", "type": "Page", "children": []},
            "tray": []
        })
        .to_string();
        let missing_props = apply_visual_patch(
            &broken_doc,
            &patch(vec![missing_props_id], None, Some(serde_json::json!({"tone": "accent"})), None),
        )
        .unwrap_err();
        assert!(missing_props.message.contains("缺少 props"));

        let text_patched = apply_visual_patch(
            &doc,
            &patch(vec![component_id], Some("New"), Some(serde_json::json!({"tone": "accent", "size": "md"})), None),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&text_patched).unwrap();
        assert_eq!(parsed["components"][component_id]["props"]["text"], "New");
        assert_eq!(parsed["components"][component_id]["props"]["tone"], "accent");
        assert_eq!(parsed["components"][component_id]["props"]["size"], "base");
        validate_composition_json(&text_patched).unwrap();

        let bad_style = apply_visual_patch(
            &doc,
            &patch(vec![component_id], None, Some(serde_json::json!({"level": 2})), None),
        )
        .unwrap_err();
        assert!(bad_style.message.contains("不支持所选样式属性"));

        let bad_text = apply_visual_patch(
            &doc,
            &patch(vec![svg_id], Some("nope"), None, None),
        )
        .unwrap_err();
        assert!(bad_text.message.contains("不支持文本替换补丁"));

        let svg_asset = apply_visual_patch_with_assets(
            &doc,
            &patch(vec![svg_id], None, None, Some("pic")),
            Some(svg),
            None,
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&svg_asset).unwrap();
        assert_eq!(parsed["components"][svg_id]["props"]["content"], svg);
        assert_eq!(parsed["components"][svg_id]["props"]["title"], "图片 pic");

        let svg_asset_no_content = apply_visual_patch(
            &doc,
            &patch(vec![svg_id], None, None, Some("pic2")),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&svg_asset_no_content).unwrap();
        assert_eq!(parsed["components"][svg_id]["props"]["title"], "图片 pic2");
        assert_eq!(parsed["components"][svg_id]["props"]["content"], svg);

        let md_asset = apply_visual_patch_with_assets(
            &doc,
            &patch(vec![md_id], None, None, Some("pic")),
            None,
            Some(data_url),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&md_asset).unwrap();
        assert!(parsed["components"][md_id]["props"]["content"]
            .as_str()
            .unwrap()
            .contains(data_url));
        let md_fallback = apply_visual_patch(
            &doc,
            &patch(vec![md_id], None, None, Some("pic3")),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&md_fallback).unwrap();
        assert!(parsed["components"][md_id]["props"]["content"]
            .as_str()
            .unwrap()
            .contains("asset://pic3"));
        let bad_asset = apply_visual_patch(
            &doc,
            &patch(vec![component_id], None, None, Some("pic")),
        )
        .unwrap_err();
        assert!(bad_asset.message.contains("不支持图片资源补丁"));

        let container_bad_style = apply_visual_patch(
            &doc,
            &patch(vec!["grid"], None, Some(serde_json::json!({"align": "center"})), None),
        )
        .unwrap_err();
        assert!(container_bad_style.message.contains("v2 容器"));

        let page_text = apply_visual_patch(
            &doc,
            &patch(vec!["page"], Some("Tip"), None, None),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&page_text).unwrap();
        assert_eq!(parsed["layout"]["title"], "Tip");
        validate_composition_json(&page_text).unwrap();

        let grid_text = apply_visual_patch(
            &doc,
            &patch(vec!["grid"], Some("nope"), None, None),
        )
        .unwrap_err();
        assert!(grid_text.message.contains("不支持文本替换补丁"));
        let grid_asset = apply_visual_patch(
            &doc,
            &patch(vec!["grid"], None, None, Some("pic")),
        )
        .unwrap_err();
        assert!(grid_asset.message.contains("不支持图片资源补丁"));
    }

    #[test]
    fn v1_visual_patch_covers_non_object_root_text_style_and_asset_branches() {
        let non_object_root = r#"{"schemaVersion":1,"root":[]}"#;
        let err = apply_visual_patch(
            non_object_root,
            &patch(vec!["missing"], Some("x"), None, None),
        )
        .unwrap_err();
        assert!(err.kind == crate::contract::ErrorKind::NotFound);
        let missing_root = r#"{"schemaVersion":1}"#;
        assert!(apply_visual_patch(
            missing_root,
            &patch(vec!["missing"], Some("x"), None, None),
        )
        .is_err());

        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>";
        let doc = serde_json::json!({
            "schemaVersion": 1,
            "root": {
                "id": "root", "type": "Page", "children": [
                    {"id": "sec", "type": "Section", "children": []},
                    {"id": "md", "type": "Markdown", "content": "# Old"},
                    {"id": "svg", "type": "Svg", "content": svg},
                    {"id": "text", "type": "Text", "text": "keep"}
                ]
            }
        })
        .to_string();

        let section_text = apply_visual_patch(&doc, &patch(vec!["sec"], Some("Sec Title"), None, None)).unwrap();
        let parsed: Value = serde_json::from_str(&section_text).unwrap();
        assert_eq!(parsed["root"]["children"][0]["title"], "Sec Title");
        let root_text = apply_visual_patch(&doc, &patch(vec!["root"], Some("Page Title"), None, None)).unwrap();
        let parsed: Value = serde_json::from_str(&root_text).unwrap();
        assert_eq!(parsed["root"]["title"], "Page Title");
        let md_text = apply_visual_patch(&doc, &patch(vec!["md"], Some("# New"), None, None)).unwrap();
        let parsed: Value = serde_json::from_str(&md_text).unwrap();
        assert_eq!(parsed["root"]["children"][1]["content"], "# New");
        let unsupported_text = apply_visual_patch(&doc, &patch(vec!["svg"], Some("ignored"), None, None)).unwrap();
        let parsed: Value = serde_json::from_str(&unsupported_text).unwrap();
        assert_eq!(parsed["root"]["children"][2]["content"], svg);

        let unsupported_style = apply_visual_patch(
            &doc,
            &patch(vec!["svg"], None, Some(serde_json::json!({"tone": "accent"})), None),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&unsupported_style).unwrap();
        assert!(parsed["root"]["children"][2].get("tone").is_none());

        let svg_asset = apply_visual_patch(&doc, &patch(vec!["svg"], None, None, Some("asset-1"))).unwrap();
        let parsed: Value = serde_json::from_str(&svg_asset).unwrap();
        assert_eq!(parsed["root"]["children"][2]["title"], "图片 asset-1");
        assert_eq!(parsed["root"]["children"][2]["content"], svg);

        let md_asset = apply_visual_patch(&doc, &patch(vec!["md"], None, None, Some("asset-2"))).unwrap();
        let parsed: Value = serde_json::from_str(&md_asset).unwrap();
        assert!(parsed["root"]["children"][1]["content"]
            .as_str()
            .unwrap()
            .contains("asset://asset-2"));

        let text_asset = apply_visual_patch(&doc, &patch(vec!["text"], None, None, Some("asset-3"))).unwrap();
        let parsed: Value = serde_json::from_str(&text_asset).unwrap();
        assert_eq!(parsed["root"]["children"][3]["text"], "keep");
    }
}
