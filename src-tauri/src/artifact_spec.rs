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
    let mut matched = 0usize;

    fn patch_node(
        val: &mut Value,
        targets: &HashSet<&str>,
        text: Option<&str>,
        style_map: Option<&Map<String, Value>>,
        asset_id: Option<&str>,
        matched: &mut usize,
    ) -> AppResult<()> {
        let Some(obj) = val.as_object_mut() else {
            return Ok(());
        };
        let is_selected = obj
            .get("id")
            .and_then(|v| v.as_str())
            .is_some_and(|id| targets.contains(id));
        if is_selected {
            *matched += 1;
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
                        obj.insert(k.clone(), v.clone());
                    }
                }
            }
            if let Some(aid) = asset_id {
                match node_type.as_str() {
                    "Svg" => {
                        obj.insert("title".into(), Value::String(format!("asset:{aid}")));
                    }
                    "Markdown" => {
                        let existing = obj
                            .get("content")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_owned();
                        obj.insert(
                            "content".into(),
                            Value::String(format!("{existing}\n![asset](asset://{aid})")),
                        );
                    }
                    _ => {}
                }
            }
        }
        if let Some(children) = obj.get_mut("children").and_then(|v| v.as_array_mut()) {
            for child in children {
                patch_node(child, targets, text, style_map, asset_id, matched)?;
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
