//! `python.exec` tool backed by the isolated WASM Python sandbox (`crate::compute`).
//!
//! Never executes host Python or a shell. Every invocation spawns a fresh, one-shot
//! `musecanvas_pyworker` process with Wasmtime linear memory caps, fuel/epoch
//! interruption, zero network, zero host env vars, and zero writable filesystem access.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::compute::{execute_python, platform_compute_status, ComputeExecRequest};
use crate::compute::protocol::{
    MAX_CODE_BYTES, MAX_INPUT_DATA_BYTES, MAX_TIMEOUT_MS, MIN_TIMEOUT_MS,
};
use crate::contract::{AppError, AppResult, ComputeResultDetail, ComputeRunStatus};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const TOOL_NAME: &str = "python.exec";
const MAX_RESULT_BYTES: usize = 96 * 1024;
const TOOL_TIMEOUT_SECS: u64 = 20;

pub struct PythonExecTool;

impl Default for PythonExecTool {
    fn default() -> Self {
        Self
    }
}

pub fn register(registry: &ToolRegistry) -> AppResult<()> {
    registry.register(Arc::new(PythonExecTool))
}

fn format_status_label(status: ComputeRunStatus) -> &'static str {
    match status {
        ComputeRunStatus::Ok => "ok",
        ComputeRunStatus::SyntaxError => "syntaxError",
        ComputeRunStatus::RuntimeError => "runtimeError",
        ComputeRunStatus::Timeout => "timeout",
        ComputeRunStatus::MemoryLimit => "memoryLimit",
        ComputeRunStatus::OutputLimit => "outputLimit",
        ComputeRunStatus::Cancelled => "cancelled",
    }
}

fn format_summary(result: &ComputeResultDetail) -> String {
    if result.verified {
        format!("Python 计算已验证（{} ms）", result.duration_ms)
    } else {
        match result.status {
            ComputeRunStatus::SyntaxError => "Python 语法错误（未通过验证）".to_owned(),
            ComputeRunStatus::RuntimeError => "Python 运行错误（未通过验证）".to_owned(),
            ComputeRunStatus::Timeout => "Python 执行超时已终止（未通过验证）".to_owned(),
            ComputeRunStatus::MemoryLimit => "Python 超出内存限制（未通过验证）".to_owned(),
            ComputeRunStatus::OutputLimit => "Python 输出超限已截断（未通过验证）".to_owned(),
            ComputeRunStatus::Cancelled => "Python 计算已取消".to_owned(),
            ComputeRunStatus::Ok => "Python 输出已截断（未通过验证）".to_owned(),
        }
    }
}

fn format_model_content(result: &ComputeResultDetail) -> String {
    let payload = json!({
        "status": format_status_label(result.status),
        "verified": result.verified,
        "truncated": result.truncated,
        "durationMs": result.duration_ms,
        "runtimeVersion": result.runtime_version,
        "inputLabel": result.input_label,
        "inputSha256": result.input_sha256,
        "stdout": result.stdout,
        "stderr": result.stderr,
        "structuredResult": result.structured_result,
    });
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string())
}

#[async_trait]
impl AgentTool for PythonExecTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: TOOL_NAME.into(),
            description: "Execute Python 3 standard-library code inside an isolated WASM sandbox (no network, no host env, no writable files, 64 MiB memory cap). Use `INPUT_DATA` to read optional `inputData` and call `emit_result(obj)` to return strict finite-number JSON.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "Python 3 source code to run (standard library only, 1-32768 bytes).",
                        "minLength": 1,
                        "maxLength": MAX_CODE_BYTES
                    },
                    "inputData": {
                        "type": "string",
                        "description": "Optional JSON string made available as `INPUT_DATA` inside Python (max 256 KiB).",
                        "maxLength": MAX_INPUT_DATA_BYTES
                    },
                    "inputLabel": {
                        "type": "string",
                        "description": "Optional short label describing the input dataset shown on the verification card.",
                        "maxLength": 120
                    },
                    "timeoutMs": {
                        "type": "integer",
                        "description": "Execution timeout in milliseconds (500-15000, default 5000).",
                        "minimum": MIN_TIMEOUT_MS,
                        "maximum": MAX_TIMEOUT_MS
                    }
                },
                "required": ["code"],
                "additionalProperties": false
            }),
            permission: "Local isolated WASM compute sandbox".into(),
            target: "local WASM sandbox (no network, no host files)".into(),
            outbound_fields: Vec::new(),
            result_destination: "current conversation".into(),
            timeout: Duration::from_secs(TOOL_TIMEOUT_SECS),
            max_result_bytes: MAX_RESULT_BYTES,
        }
    }

    fn precheck(&self, _context: &ToolContext, arguments: &Value) -> AppResult<()> {
        let status = platform_compute_status();
        if !status.available {
            let reason = status
                .reason
                .unwrap_or_else(|| "当前平台不可用".to_owned());
            return Err(AppError::invalid(format!(
                "隔离 Python 计算沙箱不可用：{reason}"
            )));
        }
        let code = arguments
            .get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::invalid("arguments.code is required"))?;
        if code.trim().is_empty() || code.len() > MAX_CODE_BYTES {
            return Err(AppError::invalid(format!(
                "arguments.code must be 1-{MAX_CODE_BYTES} bytes"
            )));
        }
        if let Some(data) = arguments.get("inputData").and_then(Value::as_str) {
            if data.len() > MAX_INPUT_DATA_BYTES {
                return Err(AppError::invalid(format!(
                    "arguments.inputData exceeds {MAX_INPUT_DATA_BYTES} bytes"
                )));
            }
        }
        Ok(())
    }

    async fn execute(
        &self,
        _context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        let code = arguments
            .get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::invalid("arguments.code is required"))?
            .to_owned();
        let input_data = arguments
            .get("inputData")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let input_label = arguments
            .get("inputLabel")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let timeout_ms = arguments.get("timeoutMs").and_then(Value::as_u64);

        let result = execute_python(
            ComputeExecRequest {
                code,
                input_data,
                input_label,
                timeout_ms,
            },
            cancel,
        )
        .await;

        let summary = format_summary(&result);
        let content = format_model_content(&result);

        Ok(ToolOutput {
            content,
            summary,
            side_effect_committed: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: Some(result),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::validate_arguments;

    #[test]
    fn descriptor_and_schema_validate_cleanly_in_registry() {
        let registry = ToolRegistry::new();
        register(&registry).unwrap();
        let defs = registry.definitions_for(&[TOOL_NAME.into()]).unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].name, "mc_python_exec");

        let schema = PythonExecTool.descriptor().input_schema;
        assert!(validate_arguments(&schema, &json!({ "code": "print(1 + 1)" })).is_ok());
        assert!(validate_arguments(
            &schema,
            &json!({
                "code": "emit_result(sum(INPUT_DATA))",
                "inputData": "[1,2,3]",
                "inputLabel": "numbers.json",
                "timeoutMs": 3000
            })
        )
        .is_ok());
        assert!(validate_arguments(&schema, &json!({})).is_err());
        assert!(validate_arguments(&schema, &json!({ "code": "print(1)", "timeoutMs": 100 })).is_err());
        assert!(validate_arguments(&schema, &json!({ "code": "print(1)", "extra": true })).is_err());
    }
}
