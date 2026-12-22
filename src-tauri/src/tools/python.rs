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
use crate::contract::{
    AppError, AppResult, ComputePlatformStatus, ComputeResultDetail, ComputeRunStatus,
};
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

fn validate_precheck_arguments(arguments: &Value) -> AppResult<()> {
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

fn precheck_with_status(status: ComputePlatformStatus, arguments: &Value) -> AppResult<()> {
    if !status.available {
        let reason = status
            .reason
            .unwrap_or_else(|| "当前平台不可用".to_owned());
        return Err(AppError::invalid(format!(
            "隔离 Python 计算沙箱不可用：{reason}"
        )));
    }
    validate_precheck_arguments(arguments)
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
        precheck_with_status(platform_compute_status(), arguments)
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

    fn ctx() -> ToolContext {
        ToolContext {
            conversation_id: "conv-1".to_owned(),
            assistant_message_id: "msg-1".to_owned(),
            request_id: "req-1".to_owned(),
            call_id: "call-1".to_owned(),
        }
    }

    fn sample_result(status: ComputeRunStatus, verified: bool) -> ComputeResultDetail {
        ComputeResultDetail {
            code: "print(1)".to_owned(),
            input_label: Some("input.json".to_owned()),
            input_sha256: Some("abc123".to_owned()),
            status,
            stdout: "1\n".to_owned(),
            stderr: String::new(),
            structured_result: Some(json!({ "answer": 42 })),
            duration_ms: 123,
            runtime_version: "CPython test".to_owned(),
            truncated: false,
            verified,
        }
    }

    fn platform_status(available: bool, reason: Option<&str>) -> ComputePlatformStatus {
        ComputePlatformStatus {
            available,
            platform: "windows".to_owned(),
            runtime_name: None,
            runtime_version: None,
            reason: reason.map(str::to_owned),
        }
    }

    #[test]
    fn format_status_label_and_summary_cover_all_statuses() {
        let cases = [
            (ComputeRunStatus::Ok, "ok", "Python 输出已截断（未通过验证）"),
            (
                ComputeRunStatus::SyntaxError,
                "syntaxError",
                "Python 语法错误（未通过验证）",
            ),
            (
                ComputeRunStatus::RuntimeError,
                "runtimeError",
                "Python 运行错误（未通过验证）",
            ),
            (
                ComputeRunStatus::Timeout,
                "timeout",
                "Python 执行超时已终止（未通过验证）",
            ),
            (
                ComputeRunStatus::MemoryLimit,
                "memoryLimit",
                "Python 超出内存限制（未通过验证）",
            ),
            (
                ComputeRunStatus::OutputLimit,
                "outputLimit",
                "Python 输出超限已截断（未通过验证）",
            ),
            (
                ComputeRunStatus::Cancelled,
                "cancelled",
                "Python 计算已取消",
            ),
        ];
        for (status, label, summary) in cases {
            assert_eq!(format_status_label(status), label);
            assert_eq!(format_summary(&sample_result(status, false)), summary);
        }

        let verified = sample_result(ComputeRunStatus::Ok, true);
        assert_eq!(format_summary(&verified), "Python 计算已验证（123 ms）");
    }

    #[test]
    fn format_model_content_serializes_full_and_sparse_results() {
        let mut result = sample_result(ComputeRunStatus::OutputLimit, false);
        result.truncated = true;
        result.stdout = "partial".to_owned();
        result.stderr = "warn".to_owned();
        let parsed: serde_json::Value =
            serde_json::from_str(&format_model_content(&result)).unwrap();
        assert_eq!(parsed["status"], "outputLimit");
        assert_eq!(parsed["verified"], false);
        assert_eq!(parsed["truncated"], true);
        assert_eq!(parsed["durationMs"], 123);
        assert_eq!(parsed["runtimeVersion"], "CPython test");
        assert_eq!(parsed["inputLabel"], "input.json");
        assert_eq!(parsed["inputSha256"], "abc123");
        assert_eq!(parsed["stdout"], "partial");
        assert_eq!(parsed["stderr"], "warn");
        assert_eq!(parsed["structuredResult"], json!({ "answer": 42 }));

        let sparse = ComputeResultDetail {
            code: String::new(),
            input_label: None,
            input_sha256: None,
            status: ComputeRunStatus::Ok,
            stdout: String::new(),
            stderr: String::new(),
            structured_result: None,
            duration_ms: 0,
            runtime_version: "v".to_owned(),
            truncated: false,
            verified: true,
        };
        let parsed = serde_json::from_str::<serde_json::Value>(&format_model_content(&sparse))
            .unwrap();
        assert!(parsed["inputLabel"].is_null());
        assert!(parsed["inputSha256"].is_null());
        assert!(parsed["structuredResult"].is_null());
        assert_eq!(parsed["status"], "ok");
    }

    #[test]
    fn descriptor_exposes_safety_metadata_and_rejects_duplicate_registration() {
        let descriptor = PythonExecTool.descriptor();
        assert_eq!(descriptor.name, TOOL_NAME);
        assert!(descriptor.permission.contains("Local isolated WASM compute sandbox"));
        assert!(descriptor.outbound_fields.is_empty());
        assert_eq!(descriptor.result_destination, "current conversation");
        assert_eq!(descriptor.timeout, Duration::from_secs(TOOL_TIMEOUT_SECS));
        assert_eq!(descriptor.max_result_bytes, MAX_RESULT_BYTES);
        assert_eq!(descriptor.input_schema["additionalProperties"], false);
        assert_eq!(descriptor.input_schema["required"], json!(["code"]));
        assert_eq!(
            descriptor.input_schema["properties"]["code"]["maxLength"],
            json!(MAX_CODE_BYTES)
        );
        assert_eq!(
            descriptor.input_schema["properties"]["inputData"]["maxLength"],
            json!(MAX_INPUT_DATA_BYTES)
        );
        assert_eq!(
            descriptor.input_schema["properties"]["timeoutMs"]["minimum"],
            json!(MIN_TIMEOUT_MS)
        );
        assert_eq!(
            descriptor.input_schema["properties"]["timeoutMs"]["maximum"],
            json!(MAX_TIMEOUT_MS)
        );

        let registry = ToolRegistry::new();
        register(&registry).unwrap();
        let dup = register(&registry).unwrap_err();
        assert!(dup.message.contains("collision"));
    }

    #[test]
    fn precheck_handles_platform_unavailability_and_argument_limits() {
        let valid_args = json!({ "code": "print(1)" });
        let unavailable = precheck_with_status(
            platform_status(false, Some("missing worker")),
            &valid_args,
        )
        .unwrap_err();
        assert_eq!(unavailable.kind, crate::contract::ErrorKind::Invalid);
        assert!(unavailable.message.contains("隔离 Python 计算沙箱不可用：missing worker"));

        let no_reason = precheck_with_status(platform_status(false, None), &valid_args).unwrap_err();
        assert!(no_reason.message.contains("当前平台不可用"));

        let available = platform_status(true, None);
        assert!(precheck_with_status(available.clone(), &valid_args).is_ok());
        assert!(precheck_with_status(
            available.clone(),
            &json!({ "code": "emit_result(sum(INPUT_DATA))", "inputData": "[]" })
        )
        .is_ok());
        // Non-string inputData is ignored by precheck (schema handles type validation).
        assert!(precheck_with_status(
            available.clone(),
            &json!({ "code": "x", "inputData": 42, "inputLabel": 7 })
        )
        .is_ok());

        let missing = precheck_with_status(available.clone(), &json!({})).unwrap_err();
        assert!(missing.message.contains("arguments.code is required"));
        let non_string =
            precheck_with_status(available.clone(), &json!({ "code": 123 })).unwrap_err();
        assert!(non_string.message.contains("arguments.code is required"));

        for blank in ["", "   \n\t"] {
            let err = precheck_with_status(available.clone(), &json!({ "code": blank }))
                .unwrap_err();
            assert!(err.message.contains("arguments.code must be 1-"));
        }
        let max_code = "a".repeat(MAX_CODE_BYTES);
        assert!(precheck_with_status(available.clone(), &json!({ "code": max_code })).is_ok());
        let over_code = "a".repeat(MAX_CODE_BYTES + 1);
        let over_code_err =
            precheck_with_status(available.clone(), &json!({ "code": over_code })).unwrap_err();
        assert!(over_code_err.message.contains("arguments.code must be 1-"));

        let max_input = "x".repeat(MAX_INPUT_DATA_BYTES);
        assert!(precheck_with_status(
            available.clone(),
            &json!({ "code": "print(1)", "inputData": max_input })
        )
        .is_ok());
        let over_input = "x".repeat(MAX_INPUT_DATA_BYTES + 1);
        let over_input_err = precheck_with_status(
            available,
            &json!({ "code": "print(1)", "inputData": over_input }),
        )
        .unwrap_err();
        assert!(over_input_err.message.contains("arguments.inputData exceeds"));

        let status = platform_compute_status();
        let live = PythonExecTool.precheck(&ctx(), &valid_args);
        assert_eq!(live.is_ok(), status.available);
        let unavailable_message = live.err().map(|error| error.message);
        assert!(unavailable_message
            .as_deref()
            .is_none_or(|message| message.contains("隔离 Python 计算沙箱不可用")));
        let _default_tool = PythonExecTool::default();
    }

    #[tokio::test]
    async fn execute_reports_validation_failures_without_starting_sandbox() {
        let tool = PythonExecTool;

        let missing = tool
            .execute(ctx(), json!({}), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(missing.message.contains("arguments.code is required"));

        let blank = tool
            .execute(ctx(), json!({ "code": "   " }), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(blank.summary, "Python 运行错误（未通过验证）");
        assert!(!blank.side_effect_committed);
        assert!(blank.artifact_id.is_none());
        assert!(blank.compute_result.is_some());
        let detail = blank.compute_result.clone().unwrap();
        assert_eq!(detail.status, ComputeRunStatus::RuntimeError);
        assert!(!detail.verified);
        assert!(!detail.truncated);
        assert!(detail.stderr.contains("代码长度必须"));
        let content: serde_json::Value = serde_json::from_str(&blank.content).unwrap();
        assert_eq!(content["status"], "runtimeError");
        assert_eq!(content["verified"], false);
        assert_eq!(content["stderr"], detail.stderr);

        let over_code = "a".repeat(MAX_CODE_BYTES + 1);
        let over_code_out = tool
            .execute(
                ctx(),
                json!({ "code": over_code }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let over_code_detail = over_code_out.compute_result.unwrap();
        assert_eq!(over_code_detail.status, ComputeRunStatus::RuntimeError);
        assert!(over_code_detail.stderr.contains("代码长度必须"));

        let over_input = "x".repeat(MAX_INPUT_DATA_BYTES + 1);
        let over_input_out = tool
            .execute(
                ctx(),
                json!({
                    "code": "print(1)",
                    "inputData": over_input,
                    "inputLabel": "big.json"
                }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(over_input_out.summary, "Python 运行错误（未通过验证）");
        let detail = over_input_out.compute_result.clone().unwrap();
        assert_eq!(detail.status, ComputeRunStatus::RuntimeError);
        assert_eq!(detail.input_label.as_deref(), Some("big.json"));
        assert_eq!(detail.input_sha256.as_deref().map(str::len), Some(64));
        assert!(detail.stderr.contains("inputData 超过"));
        let content: serde_json::Value = serde_json::from_str(&over_input_out.content).unwrap();
        assert_eq!(content["status"], "runtimeError");
        assert_eq!(content["inputLabel"], "big.json");
        assert!(content["inputSha256"].as_str().is_some_and(|s| s.len() == 64));
    }
}
