//! Wire protocol shared between the MuseCanvas host supervisor and the
//! one-shot `musecanvas_pyworker` WASM sandbox process.

use crate::contract::ComputeRunStatus;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_CODE_BYTES: usize = 32 * 1024;
pub const MAX_INPUT_DATA_BYTES: usize = 256 * 1024;
pub const MAX_STDOUT_BYTES: usize = 64 * 1024;
pub const MAX_STDERR_BYTES: usize = 32 * 1024;
pub const MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_WORKER_RESPONSE_BYTES: usize = 256 * 1024;
pub const MAX_STRUCTURED_RESULT_BYTES: usize = 64 * 1024;

pub const MIN_TIMEOUT_MS: u64 = 500;
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
pub const MAX_TIMEOUT_MS: u64 = 15_000;

/// Conservative instruction fuel cap complementing wall-clock epoch interruption.
pub const DEFAULT_FUEL_BUDGET: u64 = 10_000_000_000;

pub const RUNTIME_NAME: &str = "CPython WASM (wasm32-wasip1)";
pub const RUNTIME_VERSION: &str = "CPython 3.15.3 (WASI)";

/// Single-line prefix printed by the sandbox bootstrap helper `emit_result(value)`.
pub const RESULT_MARKER_PREFIX: &str = "__MUSECANVAS_RESULT_JSON__:";

/// Request written as a single JSON payload to `musecanvas_pyworker` stdin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerRequest {
    pub code: String,
    #[serde(default)]
    pub input_data: Option<String>,
    pub timeout_ms: u64,
    pub memory_limit_bytes: usize,
    pub max_stdout_bytes: usize,
    pub max_stderr_bytes: usize,
    pub wasm_path: String,
    pub lib_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwasm_path: Option<String>,
}

/// Response emitted as a single JSON payload on `musecanvas_pyworker` stdout.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerResponse {
    pub status: ComputeRunStatus,
    pub stdout: String,
    pub stderr: String,
    #[serde(default)]
    pub structured_result_json: Option<String>,
    pub duration_ms: u64,
    pub truncated: bool,
    pub runtime_version: String,
}

/// Truncate a UTF-8 byte buffer without splitting a multi-byte character.
/// Returns `(text, was_truncated)`.
pub fn truncate_utf8_lossy(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && (bytes[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
    (text, true)
}

/// Extract the last `__MUSECANVAS_RESULT_JSON__:` line from stdout if present.
/// Returns `(cleaned_stdout, Option<raw_json>)`.
pub fn extract_structured_result(stdout: &str) -> (String, Option<String>) {
    let mut kept_lines = Vec::new();
    let mut last_json: Option<String> = None;

    for line in stdout.split('\n') {
        let trimmed = line.strip_suffix('\r').unwrap_or(line);
        if let Some(payload) = trimmed.strip_prefix(RESULT_MARKER_PREFIX) {
            last_json = Some(payload.to_owned());
        } else {
            kept_lines.push(line);
        }
    }

    if last_json.is_some() {
        (kept_lines.join("\n"), last_json)
    } else {
        (stdout.to_owned(), None)
    }
}

/// Parse and strictly validate structured JSON output so that only finite
/// numbers are accepted (`NaN`, `Infinity`, and `-Infinity` are rejected).
pub fn parse_finite_json(raw: &str) -> Result<Value, String> {
    if raw.len() > MAX_STRUCTURED_RESULT_BYTES {
        return Err(format!(
            "structured result exceeds {} bytes",
            MAX_STRUCTURED_RESULT_BYTES
        ));
    }
    let value: Value = serde_json::from_str(raw)
        .map_err(|err| format!("structured result is not valid strict JSON: {err}"))?;
    ensure_finite_numbers(&value)?;
    Ok(value)
}

fn ensure_finite_numbers(value: &Value) -> Result<(), String> {
    match value {
        Value::Number(num) => {
            if let Some(f) = num.as_f64() {
                if !f.is_finite() {
                    return Err("structured result contains non-finite number".into());
                }
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                ensure_finite_numbers(item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for val in map.values() {
                ensure_finite_numbers(val)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Build the Python wrapper script that runs inside the WASM CPython runtime.
///
/// Safety note: this wrapper is NOT a security boundary — isolation is enforced
/// by Wasmtime linear memory limits, fuel/epoch interruption, zero WASI env/net/
/// writable-fs capabilities, and the host OS Job Object / process boundary.
/// The wrapper only provides convenient `INPUT_DATA` loading, `emit_result(...)`
/// strict JSON serialization (`allow_nan=False`), and structured error reporting.
pub fn build_python_bootstrap(user_code: &str, input_data: Option<&str>) -> String {
    let encoded_code = serde_json::to_string(user_code).unwrap_or_else(|_| "\"\"".to_owned());
    let encoded_input = match input_data {
        Some(data) => serde_json::to_string(data).unwrap_or_else(|_| "null".to_owned()),
        None => "None".to_owned(),
    };
    let marker = serde_json::to_string(RESULT_MARKER_PREFIX).unwrap_or_else(|_| "\"\"".to_owned());

    format!(
        r#"import json, sys

_MC_RAW_INPUT = {encoded_input}
if _MC_RAW_INPUT is not None:
    try:
        INPUT_DATA = json.loads(_MC_RAW_INPUT)
    except Exception:
        INPUT_DATA = _MC_RAW_INPUT
else:
    INPUT_DATA = None

_MC_MARKER = {marker}

def emit_result(value):
    text = json.dumps(value, ensure_ascii=False, allow_nan=False)
    print(_MC_MARKER + text, flush=True)

_MC_CODE = {encoded_code}
_MC_NS = {{
    "__name__": "__main__",
    "INPUT_DATA": INPUT_DATA,
    "emit_result": emit_result,
}}

try:
    _MC_COMPILED = compile(_MC_CODE, "<musecanvas>", "exec")
except SyntaxError:
    import traceback
    sys.stderr.write("SYNTAX_ERROR\n")
    traceback.print_exc(file=sys.stderr)
    sys.exit(2)

try:
    exec(_MC_COMPILED, _MC_NS, _MC_NS)
except SystemExit:
    raise
except BaseException:
    import traceback
    sys.stderr.write("RUNTIME_ERROR\n")
    traceback.print_exc(file=sys.stderr)
    sys.exit(1)
"#
    )
}

#[cfg(test)]
mod e04 {
    use super::*;

    #[test]
    fn regression_protocol_extracts_strict_finite_structured_result_and_rejects_nan() {
        let stdout = format!("info\n{RESULT_MARKER_PREFIX}{{\"total\":450,\"groups\":[{{\"region\":\"华东\",\"sum\":200}}]}}");
        let (clean, raw) = extract_structured_result(&stdout);
        assert_eq!(clean, "info");
        let parsed = parse_finite_json(raw.as_deref().unwrap()).unwrap();
        assert_eq!(parsed["total"], 450);
        assert!(parse_finite_json("{\"v\": NaN}").is_err());
    }

    #[test]
    fn gap_chart_dataset_binding_and_stale_recompute_table() {
        let conn = crate::repo::test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='chart_data_bindings')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RE04 gap: 缺少 chart_data_bindings 表以保存 datasetVersion/range/scriptHash/seriesMap 并在改源时触发重算提示"
        );
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;

    #[test]
    fn protocol_extraction_validation_and_bootstrap_variants() {
        let (clean, raw) = extract_structured_result("plain\noutput\n");
        assert_eq!(clean, "plain\noutput\n");
        assert_eq!(raw, None);

        let (clean, raw) = extract_structured_result(
            "first\r\n__MUSECANVAS_RESULT_JSON__:{\"a\":1}\nsecond\n__MUSECANVAS_RESULT_JSON__:{\"b\":2}\r\n",
        );
        assert!(clean.contains("first") && clean.contains("second"));
        assert_eq!(raw.as_deref(), Some("{\"b\":2}"));

        let huge = "x".repeat(MAX_STRUCTURED_RESULT_BYTES + 1);
        assert!(parse_finite_json(&huge)
            .unwrap_err()
            .contains("exceeds"));
        assert!(parse_finite_json("not json").unwrap_err().contains("strict JSON"));
        assert_eq!(
            parse_finite_json("[1,{\"n\":2},true,null]").unwrap(),
            serde_json::json!([1, {"n": 2}, true, null])
        );

        let with_input = build_python_bootstrap("print('hi')", Some("{\"a\":1}"));
        assert!(with_input.contains("\"print('hi')\""));
        assert!(with_input.contains("json.loads"));
        assert!(with_input.contains("emit_result"));
        let without_input = build_python_bootstrap("x = 1", None);
        assert!(without_input.contains("_MC_RAW_INPUT = None"));
        assert!(without_input.contains("x = 1"));

        let (text, truncated) = truncate_utf8_lossy("中文".as_bytes(), 4);
        assert_eq!(text, "中");
        assert!(truncated);
        let (text, truncated) = truncate_utf8_lossy(b"abc", 10);
        assert_eq!(text, "abc");
        assert!(!truncated);
    }
}
