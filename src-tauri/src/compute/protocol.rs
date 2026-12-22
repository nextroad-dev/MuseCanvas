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
mod tests {
    use super::*;

    #[test]
    fn truncate_lossy_handles_exact_limit_invalid_utf8_and_continuation_boundaries() {
        let (text, truncated) = truncate_utf8_lossy(b"hello", 8);
        assert_eq!(text, "hello");
        assert!(!truncated);

        let (text, truncated) = truncate_utf8_lossy(&[0xFF, 0xFE, b'a'], 2);
        assert!(truncated);
        assert!(text.contains('\u{FFFD}'));

        // Cutting in the middle of a multi-byte char backs up to the boundary.
        let bytes = "a中b".as_bytes();
        let (text, truncated) = truncate_utf8_lossy(bytes, 3);
        assert!(truncated);
        assert_eq!(text, "a");
    }

    #[test]
    fn structured_result_extraction_handles_absent_and_crlf_lines() {
        assert_eq!(
            extract_structured_result("plain line\nsecond"),
            ("plain line\nsecond".to_owned(), None)
        );
        let stdout = "keep\r\n__MUSECANVAS_RESULT_JSON__:{\"a\":1}\r\n__MUSECANVAS_RESULT_JSON__:[2]\r\n";
        let (cleaned, raw) = extract_structured_result(stdout);
        assert_eq!(raw.as_deref(), Some("[2]"));
        assert!(cleaned.contains("keep"));
        assert!(!cleaned.contains("__MUSECANVAS_RESULT_JSON__"));
    }

    #[test]
    fn finite_json_rejects_oversize_and_nested_values_validate() {
        let oversized = " ".repeat(MAX_STRUCTURED_RESULT_BYTES + 1);
        assert!(parse_finite_json(&oversized).is_err());
        assert!(parse_finite_json(r#"{"nested":[1,2,{"x":3.5}],"ok":true,"s":"t"}"#).is_ok());
        assert!(parse_finite_json(r#"{"nested":[1,{"x":NaN}]}"#).is_err());
    }

    #[test]
    fn python_bootstrap_embeds_code_input_and_marker_safely() {
        let none_script = build_python_bootstrap("print('hi')", None);
        assert!(none_script.contains("_MC_RAW_INPUT = None"));
        assert!(none_script.contains("_MC_CODE = \"print('hi')\""));
        assert!(none_script.contains(RESULT_MARKER_PREFIX));
        assert!(none_script.contains("INPUT_DATA = None"));

        let with_input = build_python_bootstrap("x = \"quoted\"\n", Some(r#"{"a":1}"#));
        assert!(with_input.contains(r#"_MC_RAW_INPUT = "{\"a\":1}""#));
        assert!(with_input.contains(r#"_MC_CODE = "x = \"quoted\"\n""#));
        assert!(with_input.contains("json.loads(_MC_RAW_INPUT)"));

        // Non-ASCII and control characters must still serialize into valid JSON strings.
        let unicode = build_python_bootstrap("print('中文')\t", Some("输入"));
        assert!(unicode.contains("print('中文')"));
        assert!(unicode.contains("输入"));
    }
}
