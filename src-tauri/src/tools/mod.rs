//! Unified, explicit Agent tool registry. Registration is separate from enabling and
//! per-call approval; neither registry presence nor model availability grants access.

pub mod artifact;
pub mod attachment;
pub mod conversation;
pub mod mcp;
pub mod memory;
pub mod python;
pub mod task_progress;
pub mod web_browser;
pub mod web_fetch;
pub mod web_fetch_html;
pub mod web_fetch_net;
pub mod web_fetch_pipeline;
pub mod web_fetch_providers;
pub mod web_search;

use crate::contract::{AppError, AppResult, ArtifactType, ChatEvent, ComputeResultDetail, Protocol, ToolApprovalDecision};
use crate::provider::ToolDefinition;
use async_trait::async_trait;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Coarse, privacy-safe failure classification for local tool-calling diagnostics.
/// Never carries raw argument values, user prompts, or credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolFailureCategory {
    ProtocolFinishReason,
    JsonParse,
    UnknownTool,
    SchemaValidation,
    PrecheckRejected,
    GuideGate,
    Timeout,
    UpstreamError,
    ExecutionError,
}

impl ToolFailureCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProtocolFinishReason => "protocol_finish_reason",
            Self::JsonParse => "json_parse",
            Self::UnknownTool => "unknown_tool",
            Self::SchemaValidation => "schema_validation",
            Self::PrecheckRejected => "precheck_rejected",
            Self::GuideGate => "guide_gate",
            Self::Timeout => "timeout",
            Self::UpstreamError => "upstream_error",
            Self::ExecutionError => "execution_error",
        }
    }
}

/// Logs one structured, secret-free diagnostic line for local tool-call observability.
pub fn log_tool_failure(
    tool_name: &str,
    protocol: Option<Protocol>,
    category: ToolFailureCategory,
    recovered: bool,
) {
    let protocol_label = match protocol {
        Some(Protocol::OpenAiChat) => "openai-chat",
        Some(Protocol::OpenAiResponses) => "openai-responses",
        Some(Protocol::Anthropic) => "anthropic",
        Some(Protocol::Gemini) => "gemini",
        None => "unknown",
    };
    eprintln!(
        "[tool-diag] tool={tool_name} protocol={protocol_label} category={} recovered={recovered}",
        category.as_str()
    );
}

const MAX_SCHEMA_BYTES: usize = 32 * 1024;
const MAX_SCHEMA_NODES: usize = 256;
const MAX_SCHEMA_DEPTH: usize = 8;
const MAX_TOOL_NAME_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDescriptor {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub permission: String,
    pub target: String,
    pub outbound_fields: Vec<String>,
    pub result_destination: String,
    pub timeout: Duration,
    pub max_result_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolContext {
    pub conversation_id: String,
    pub assistant_message_id: String,
    pub request_id: String,
    pub call_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutput {
    pub content: String,
    pub summary: String,
    pub side_effect_committed: bool,
    pub artifact_id: Option<String>,
    pub artifact_version_id: Option<String>,
    pub artifact_title: Option<String>,
    pub artifact_type: Option<ArtifactType>,
    pub artifact_operation: Option<String>,
    pub compute_result: Option<ComputeResultDetail>,
}

#[async_trait]
pub trait AgentTool: Send + Sync {
    fn descriptor(&self) -> ToolDescriptor;

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput>;

    /// Cheap check run before the user is asked to approve a call. A tool can use it to refuse a
    /// call that would fail anyway (for example because a prerequisite was not met), so the user
    /// is never asked to approve something that cannot run. The default accepts every call.
    fn precheck(&self, _context: &ToolContext, _arguments: &Value) -> AppResult<()> {
        Ok(())
    }

    /// Optional human-readable wire name exposed to models while keeping `descriptor().name`
    /// (`registry_name`) stable for persisted permissions.
    fn wire_name_hint(&self) -> Option<String> {
        None
    }
}

#[derive(Clone)]
pub struct RegisteredTool {
    pub descriptor: ToolDescriptor,
    pub wire_name: String,
    handler: Arc<dyn AgentTool>,
}

impl RegisteredTool {
    pub async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        self.handler.execute(context, arguments, cancel).await
    }

    pub fn precheck(&self, context: &ToolContext, arguments: &Value) -> AppResult<()> {
        self.handler.precheck(context, arguments)
    }

    pub fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.wire_name.clone(),
            description: self.descriptor.description.clone(),
            parameters: self.descriptor.input_schema.clone(),
        }
    }
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: RwLock<HashMap<String, RegisteredTool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, handler: Arc<dyn AgentTool>) -> AppResult<()> {
        let descriptor = handler.descriptor();
        validate_descriptor(&descriptor)?;
        let wire_name = match handler.wire_name_hint() {
            Some(hint) => validate_wire_name(&hint)?,
            None => protocol_alias(&descriptor.name)?,
        };
        let mut tools = self
            .tools
            .write()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?;
        if tools.contains_key(&descriptor.name)
            || tools.values().any(|tool| tool.wire_name == wire_name)
        {
            return Err(AppError::invalid(format!(
                "tool name or protocol alias collision: {}",
                descriptor.name
            )));
        }
        tools.insert(
            descriptor.name.clone(),
            RegisteredTool {
                descriptor,
                wire_name,
                handler,
            },
        );
        Ok(())
    }

    pub fn definitions_for(&self, enabled_names: &[String]) -> AppResult<Vec<ToolDefinition>> {
        let tools = self
            .tools
            .read()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?;
        let mut selected = Vec::new();
        for name in enabled_names {
            let tool = tools.get(name).ok_or_else(|| {
                AppError::invalid(format!("enabled tool is not registered: {name}"))
            })?;
            selected.push(tool.definition());
        }
        Ok(selected)
    }

    pub fn resolve_wire_name(&self, wire_name: &str) -> AppResult<RegisteredTool> {
        let tools = self
            .tools
            .read()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?;
        tools
            .values()
            .find(|tool| tool.wire_name == wire_name)
            .cloned()
            .ok_or_else(|| {
                AppError::invalid(format!("model requested an unknown tool: {wire_name}"))
            })
    }

    /// Resolves a model-emitted tool name: prefers exact `wire_name`, then falls back to
    /// exact `descriptor.name` (e.g. `artifact.create`) or normalized alias (`web_search`)
    /// so prompt names and wire aliases never drift. Callers must still enforce `enabled_tools`.
    pub fn resolve_model_tool_name(&self, requested_name: &str) -> AppResult<RegisteredTool> {
        let trimmed = requested_name.trim();
        let tools = self
            .tools
            .read()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?;
        if let Some(found) = tools.values().find(|tool| tool.wire_name == trimmed) {
            return Ok(found.clone());
        }
        if let Some(found) = tools.get(trimmed) {
            return Ok(found.clone());
        }
        if let Ok(aliased) = protocol_alias(trimmed) {
            if let Some(found) = tools.values().find(|tool| tool.wire_name == aliased) {
                return Ok(found.clone());
            }
        }
        if let Some(stripped) = trimmed.strip_prefix("mc_") {
            let mut matches = tools.values().filter(|tool| {
                protocol_alias(&tool.descriptor.name)
                    .ok()
                    .and_then(|a| a.strip_prefix("mc_").map(|s| s == stripped))
                    .unwrap_or(false)
            });
            if let (Some(only), None) = (matches.next(), matches.next()) {
                return Ok(only.clone());
            }
        }
        Err(AppError::invalid(format!(
            "model requested an unknown tool: {trimmed}"
        )))
    }

    pub fn unregister(&self, name: &str) -> AppResult<Option<RegisteredTool>> {
        Ok(self
            .tools
            .write()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?
            .remove(name))
    }

    pub fn unregister_prefix(&self, prefix: &str) -> AppResult<()> {
        self.tools
            .write()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?
            .retain(|name, _| !name.starts_with(prefix));
        Ok(())
    }

    pub fn list(&self) -> AppResult<Vec<ToolDescriptor>> {
        let tools = self
            .tools
            .read()
            .map_err(|_| AppError::internal("tool registry lock poisoned"))?;
        let mut descriptors = tools
            .values()
            .map(|tool| tool.descriptor.clone())
            .collect::<Vec<_>>();
        descriptors.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(descriptors)
    }
}

#[derive(Default)]
pub struct ToolApprovalManager {
    pending: Mutex<HashMap<String, PendingApproval>>,
}

struct PendingApproval {
    request_id: String,
    call_id: String,
    sender: oneshot::Sender<ToolApprovalDecision>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovalPresentation {
    pub headline: Option<String>,
    pub recipient: Option<String>,
    pub outbound_preview: Option<String>,
    pub cost_hint: Option<String>,
    pub risk_note: Option<String>,
}

impl ToolApprovalManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn request(
        &self,
        context: &ToolContext,
        descriptor: &ToolDescriptor,
        parameter_names: Vec<String>,
        cancel: &CancellationToken,
        emit: impl FnOnce(ChatEvent),
    ) -> AppResult<ToolApprovalDecision> {
        self.request_with_presentation(
            context,
            descriptor,
            parameter_names,
            ApprovalPresentation::default(),
            cancel,
            emit,
        )
        .await
    }

    pub async fn request_with_presentation(
        &self,
        context: &ToolContext,
        descriptor: &ToolDescriptor,
        parameter_names: Vec<String>,
        presentation: ApprovalPresentation,
        cancel: &CancellationToken,
        emit: impl FnOnce(ChatEvent),
    ) -> AppResult<ToolApprovalDecision> {
        let approval_id = uuid::Uuid::now_v7().to_string();
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .map_err(|_| AppError::internal("tool approval lock poisoned"))?
            .insert(
                approval_id.clone(),
                PendingApproval {
                    request_id: context.request_id.clone(),
                    call_id: context.call_id.clone(),
                    sender,
                },
            );
        emit(ChatEvent::ToolApprovalRequired {
            request_id: context.request_id.clone(),
            call_id: context.call_id.clone(),
            approval_id: approval_id.clone(),
            tool_name: descriptor.name.clone(),
            permission: descriptor.permission.clone(),
            summary: descriptor.description.clone(),
            target: descriptor.target.clone(),
            outbound_fields: descriptor.outbound_fields.clone(),
            parameter_names,
            result_destination: descriptor.result_destination.clone(),
            headline: presentation.headline,
            recipient: presentation.recipient,
            outbound_preview: presentation.outbound_preview,
            cost_hint: presentation.cost_hint,
            risk_note: presentation.risk_note,
        });

        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AppError::invalid("tool approval cancelled")),
            decision = receiver => decision.map_err(|_| AppError::invalid("tool approval was closed")),
        };
        self.pending
            .lock()
            .map_err(|_| AppError::internal("tool approval lock poisoned"))?
            .remove(&approval_id);
        result
    }

    pub fn resolve(
        &self,
        request_id: &str,
        call_id: &str,
        approval_id: &str,
        decision: ToolApprovalDecision,
    ) -> AppResult<()> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| AppError::internal("tool approval lock poisoned"))?;
        let entry = pending
            .get(approval_id)
            .ok_or_else(|| AppError::not_found("tool approval is expired or already resolved"))?;
        if entry.request_id != request_id || entry.call_id != call_id {
            return Err(AppError::invalid(
                "tool approval does not match this request and call",
            ));
        }
        let entry = pending.remove(approval_id).expect("entry checked above");
        entry
            .sender
            .send(decision)
            .map_err(|_| AppError::not_found("tool approval is no longer waiting"))
    }
}

pub fn validate_descriptor(descriptor: &ToolDescriptor) -> AppResult<()> {
    if descriptor.name.is_empty()
        || descriptor.name.len() > MAX_TOOL_NAME_BYTES
        || !descriptor
            .name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(AppError::invalid(
            "tool name must be 1-64 ASCII letters, digits, dot, underscore or hyphen",
        ));
    }
    if descriptor.description.trim().is_empty() || descriptor.description.len() > 8_192 {
        return Err(AppError::invalid("tool description must be 1-8192 bytes"));
    }
    if descriptor.permission.trim().is_empty() || descriptor.target.trim().is_empty() {
        return Err(AppError::invalid(
            "tool permission and target must be explicit",
        ));
    }
    if descriptor.result_destination.trim().is_empty()
        || descriptor.timeout.is_zero()
        || descriptor.max_result_bytes == 0
    {
        return Err(AppError::invalid(
            "tool result destination, timeout and size limit are required",
        ));
    }
    let serialized = serde_json::to_vec(&descriptor.input_schema)?;
    if serialized.len() > MAX_SCHEMA_BYTES || !descriptor.input_schema.is_object() {
        return Err(AppError::invalid(
            "tool input schema must be an object under 32 KiB",
        ));
    }
    let mut nodes = 0;
    validate_schema_node(&descriptor.input_schema, 0, &mut nodes)?;
    Ok(())
}

fn validate_schema_node(value: &Value, depth: usize, nodes: &mut usize) -> AppResult<()> {
    *nodes += 1;
    if depth > MAX_SCHEMA_DEPTH || *nodes > MAX_SCHEMA_NODES {
        return Err(AppError::invalid("tool input schema is too complex"));
    }
    match value {
        Value::Object(object) => {
            if object.contains_key("$ref") || object.contains_key("$dynamicRef") {
                return Err(AppError::invalid(
                    "remote or recursive JSON Schema references are not supported",
                ));
            }
            for key in object.keys() {
                if !matches!(
                    key.as_str(),
                    "$schema"
                        | "title"
                        | "description"
                        | "type"
                        | "properties"
                        | "required"
                        | "additionalProperties"
                        | "items"
                        | "enum"
                        | "const"
                        | "minLength"
                        | "maxLength"
                        | "minItems"
                        | "maxItems"
                        | "minProperties"
                        | "maxProperties"
                        | "minimum"
                        | "maximum"
                ) {
                    return Err(AppError::invalid(format!(
                        "unsupported tool JSON Schema keyword: {key}"
                    )));
                }
            }
            if let Some(schema_type) = object.get("type") {
                if !matches!(
                    schema_type.as_str(),
                    Some("object" | "array" | "string" | "number" | "integer" | "boolean" | "null")
                ) {
                    return Err(AppError::invalid("unsupported tool JSON Schema type"));
                }
            }
            if let Some(required) = object.get("required") {
                if !required
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
                {
                    return Err(AppError::invalid(
                        "tool JSON Schema required must be a string array",
                    ));
                }
            }
            if object
                .get("properties")
                .is_some_and(|properties| !properties.is_object())
            {
                return Err(AppError::invalid(
                    "tool JSON Schema properties must be an object",
                ));
            }
            if object
                .get("additionalProperties")
                .is_some_and(|value| !value.is_boolean())
            {
                return Err(AppError::invalid(
                    "tool JSON Schema additionalProperties must be boolean",
                ));
            }
            if let Some(properties) = object.get("properties").and_then(Value::as_object) {
                for child in properties.values() {
                    validate_schema_node(child, depth + 1, nodes)?;
                }
            }
            if let Some(items) = object.get("items") {
                validate_schema_node(items, depth + 1, nodes)?;
            }
        }
        Value::Array(array) => {
            for child in array {
                validate_schema_node(child, depth + 1, nodes)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Parses raw JSON tool arguments, treating blank/empty strings (common from some providers
/// for zero-argument tools) as `{}`.
pub fn parse_tool_arguments_json(raw: &str) -> Result<Value, serde_json::Error> {
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(raw)
}

/// Computes a deterministic SHA-256 fingerprint for deduplicating repeated rejected tool calls.
pub fn argument_fingerprint(tool_name: &str, arguments: &Value) -> AppResult<String> {
    let bytes = serde_json::to_vec(&json!([tool_name, arguments]))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Applies schema-guided, lossless normalization before validation:
/// - strips explicit `null` on optional (non-required) known properties,
/// - coerces unambiguous scalar literals (e.g. `5.0` or `"5"` for `integer`, `"true"` for `boolean`).
/// Required fields and unknown keys are left intact so validation still reports real errors.
pub fn normalize_arguments(schema: &Value, arguments: &mut Value) {
    normalize_schema_value(schema, arguments);
}

fn normalize_schema_value(schema: &Value, value: &mut Value) {
    let Some(schema_obj) = schema.as_object() else {
        return;
    };
    let expected = schema_obj.get("type").and_then(Value::as_str);
    match expected {
        Some("integer") => {
            if let Some(f) = value.as_f64() {
                if value.as_i64().is_none()
                    && value.as_u64().is_none()
                    && f.is_finite()
                    && f.fract() == 0.0
                    && f >= (i64::MIN as f64)
                    && f <= (i64::MAX as f64)
                {
                    *value = Value::Number(serde_json::Number::from(f as i64));
                }
            } else if let Some(s) = value.as_str() {
                if let Ok(parsed) = s.trim().parse::<i64>() {
                    *value = Value::Number(serde_json::Number::from(parsed));
                }
            }
        }
        Some("number") => {
            if let Some(s) = value.as_str() {
                if let Ok(parsed) = s.trim().parse::<f64>() {
                    if parsed.is_finite() {
                        if let Some(num) = serde_json::Number::from_f64(parsed) {
                            *value = Value::Number(num);
                        }
                    }
                }
            }
        }
        Some("boolean") => {
            if let Some(s) = value.as_str() {
                let trimmed = s.trim();
                if trimmed.eq_ignore_ascii_case("true") {
                    *value = Value::Bool(true);
                } else if trimmed.eq_ignore_ascii_case("false") {
                    *value = Value::Bool(false);
                }
            }
        }
        Some("string") => {
            if let (Some(raw), Some(allowed)) = (
                value.as_str(),
                schema_obj.get("enum").and_then(Value::as_array),
            ) {
                let trimmed = raw.trim();
                if !allowed.iter().any(|v| v.as_str() == Some(raw)) {
                    let mut matches = allowed
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|candidate| candidate.eq_ignore_ascii_case(trimmed));
                    if let (Some(canonical), None) = (matches.next(), matches.next()) {
                        *value = Value::String(canonical.to_owned());
                    }
                }
            }
        }
        _ => {}
    }
    match value {
        Value::Object(map) => {
            let required: HashSet<&str> = schema_obj
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let Some(properties) = schema_obj.get("properties").and_then(Value::as_object) else {
                return;
            };
            let null_optionals: Vec<String> = map
                .iter()
                .filter(|(k, v)| {
                    v.is_null()
                        && properties.contains_key(k.as_str())
                        && !required.contains(k.as_str())
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in null_optionals {
                map.remove(&key);
            }
            for (key, child) in map.iter_mut() {
                if let Some(child_schema) = properties.get(key) {
                    normalize_schema_value(child_schema, child);
                }
            }
        }
        Value::Array(items) => {
            if let Some(item_schema) = schema_obj.get("items") {
                for item in items.iter_mut() {
                    normalize_schema_value(item_schema, item);
                }
            }
        }
        _ => {}
    }
}

pub fn validate_arguments(schema: &Value, arguments: &Value) -> AppResult<()> {
    if !arguments.is_object() {
        return Err(AppError::invalid("tool arguments must be a JSON object"));
    }
    validate_schema_value(schema, arguments, "arguments")
}

fn validate_schema_value(schema: &Value, value: &Value, path: &str) -> AppResult<()> {
    let Some(object) = schema.as_object() else {
        return Err(AppError::invalid("registered tool schema is malformed"));
    };
    if let Some(expected) = object.get("type").and_then(Value::as_str) {
        let valid = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => false,
        };
        if !valid {
            return Err(AppError::invalid(format!("{path} must be {expected}")));
        }
    }
    if object
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|values| !values.contains(value))
    {
        return Err(AppError::invalid(format!("{path} is not an allowed value")));
    }
    if object
        .get("const")
        .is_some_and(|expected| expected != value)
    {
        return Err(AppError::invalid(format!(
            "{path} does not match its required value"
        )));
    }
    match value {
        Value::Object(values) => {
            if let Some(required) = object.get("required").and_then(Value::as_array) {
                for key in required.iter().filter_map(Value::as_str) {
                    if !values.contains_key(key) {
                        return Err(AppError::invalid(format!("{path}.{key} is required")));
                    }
                }
            }
            let properties = object.get("properties").and_then(Value::as_object);
            if object.get("additionalProperties").and_then(Value::as_bool) == Some(false) {
                if let Some(key) = values
                    .keys()
                    .find(|key| !properties.is_some_and(|properties| properties.contains_key(*key)))
                {
                    return Err(AppError::invalid(format!("{path}.{key} is not allowed")));
                }
            }
            for (key, child) in values {
                if let Some(child_schema) = properties.and_then(|properties| properties.get(key)) {
                    validate_schema_value(child_schema, child, &format!("{path}.{key}"))?;
                }
            }
            check_count_bound(object, "minProperties", values.len(), path, true)?;
            check_count_bound(object, "maxProperties", values.len(), path, false)?;
        }
        Value::Array(values) => {
            check_count_bound(object, "minItems", values.len(), path, true)?;
            check_count_bound(object, "maxItems", values.len(), path, false)?;
            if let Some(item_schema) = object.get("items") {
                for (index, child) in values.iter().enumerate() {
                    validate_schema_value(item_schema, child, &format!("{path}[{index}]"))?;
                }
            }
        }
        Value::String(text) => {
            let length = text.chars().count();
            check_count_bound(object, "minLength", length, path, true)?;
            check_count_bound(object, "maxLength", length, path, false)?;
        }
        Value::Number(number) => {
            let Some(value) = number.as_f64() else {
                return Err(AppError::invalid(format!("{path} is not a finite number")));
            };
            if object
                .get("minimum")
                .and_then(Value::as_f64)
                .is_some_and(|min| value < min)
            {
                return Err(AppError::invalid(format!("{path} is below its minimum")));
            }
            if object
                .get("maximum")
                .and_then(Value::as_f64)
                .is_some_and(|max| value > max)
            {
                return Err(AppError::invalid(format!("{path} exceeds its maximum")));
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_count_bound(
    schema: &serde_json::Map<String, Value>,
    key: &str,
    length: usize,
    path: &str,
    is_minimum: bool,
) -> AppResult<()> {
    let Some(bound) = schema.get(key).and_then(Value::as_u64) else {
        return Ok(());
    };
    let invalid = if is_minimum {
        length < bound as usize
    } else {
        length > bound as usize
    };
    if invalid {
        Err(AppError::invalid(format!("{path} violates {key}")))
    } else {
        Ok(())
    }
}

fn protocol_alias(name: &str) -> AppResult<String> {
    let mut alias = String::from("mc_");
    for ch in name.chars() {
        alias.push(if ch == '.' || ch == '-' { '_' } else { ch });
    }
    if alias.len() > 64 {
        return Err(AppError::invalid("tool protocol alias exceeds 64 bytes"));
    }
    Ok(alias)
}

fn validate_wire_name(hint: &str) -> AppResult<String> {
    if hint.is_empty()
        || hint.len() > MAX_TOOL_NAME_BYTES
        || !hint
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(AppError::invalid(
            "tool wire name hint must be 1-64 ASCII letters, digits, underscore or hyphen",
        ));
    }
    Ok(hint.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct FakeTool {
        descriptor: ToolDescriptor,
    }

    #[async_trait]
    impl AgentTool for FakeTool {
        fn descriptor(&self) -> ToolDescriptor {
            self.descriptor.clone()
        }

        async fn execute(
            &self,
            _context: ToolContext,
            arguments: Value,
            _cancel: CancellationToken,
        ) -> AppResult<ToolOutput> {
            Ok(ToolOutput {
                content: arguments.to_string(),
                summary: "fake execution".into(),
                side_effect_committed: false,
                artifact_id: None,
                artifact_version_id: None,
                artifact_title: None,
                artifact_type: None,
                artifact_operation: None,
                compute_result: None,
            })
        }
    }

    fn fake(name: &str, schema: Value) -> Arc<dyn AgentTool> {
        Arc::new(FakeTool {
            descriptor: ToolDescriptor {
                name: name.into(),
                description: "Test-only tool".into(),
                input_schema: schema,
                permission: "Explicit test approval".into(),
                target: "local fake service".into(),
                outbound_fields: Vec::new(),
                result_destination: "current model request".into(),
                timeout: Duration::from_secs(2),
                max_result_bytes: 1024,
            },
        })
    }

    #[test]
    fn registration_is_not_enablement_and_aliases_are_collision_checked() {
        let registry = ToolRegistry::new();
        registry
            .register(fake("artifact.create", json!({"type":"object"})))
            .unwrap();
        assert!(registry.definitions_for(&[]).unwrap().is_empty());
        let enabled = registry
            .definitions_for(&["artifact.create".into()])
            .unwrap();
        assert_eq!(enabled[0].name, "mc_artifact_create");
        assert_eq!(
            registry
                .resolve_wire_name("mc_artifact_create")
                .unwrap()
                .descriptor
                .name,
            "artifact.create"
        );
        assert_eq!(
            registry
                .register(fake("artifact_create", json!({"type":"object"})))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
    }

    #[test]
    fn schema_references_and_excessive_depth_are_rejected() {
        let registry = ToolRegistry::new();
        assert_eq!(
            registry
                .register(fake(
                    "bad.ref",
                    json!({"$ref":"https://example.invalid/schema"})
                ))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        let mut nested = json!({"type":"object"});
        for _ in 0..10 {
            nested = json!({"properties":{"next":nested}});
        }
        assert_eq!(
            registry
                .register(fake("bad.depth", nested))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
    }

    #[test]
    fn arguments_are_checked_against_required_properties_and_types() {
        let schema = json!({
            "type":"object",
            "properties":{"query":{"type":"string","minLength":2}},
            "required":["query"],
            "additionalProperties":false
        });
        assert!(validate_arguments(&schema, &json!({"query":"中文"})).is_ok());
        assert!(validate_arguments(&schema, &json!({})).is_err());
        assert!(validate_arguments(&schema, &json!({"query":3})).is_err());
        assert!(validate_arguments(&schema, &json!({"query":"x"})).is_err());
        assert!(validate_arguments(&schema, &json!({"query":"ok","extra":true})).is_err());
        assert!(validate_arguments(&schema, &json!([])).is_err());
    }

    #[tokio::test]
    async fn approval_is_one_time_and_bound_to_request_and_call() {
        let manager = Arc::new(ToolApprovalManager::new());
        let tool = fake("test.tool", json!({"type":"object"}));
        let descriptor = tool.descriptor();
        let context = ToolContext {
            conversation_id: "conversation".into(),
            assistant_message_id: "assistant".into(),
            request_id: "request".into(),
            call_id: "call".into(),
        };
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let manager_for_wait = manager.clone();
        let context_for_wait = context.clone();
        let wait = tokio::spawn(async move {
            manager_for_wait
                .request(
                    &context_for_wait,
                    &descriptor,
                    vec!["query".into()],
                    &CancellationToken::new(),
                    |event| sender.send(event).unwrap(),
                )
                .await
        });
        let Some(ChatEvent::ToolApprovalRequired {
            approval_id,
            request_id,
            call_id,
            ..
        }) = receiver.recv().await
        else {
            panic!("approval event was not emitted");
        };
        assert_eq!(
            manager
                .resolve(
                    "other-request",
                    &call_id,
                    &approval_id,
                    ToolApprovalDecision::AllowOnce
                )
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        manager
            .resolve(
                &request_id,
                &call_id,
                &approval_id,
                ToolApprovalDecision::AllowOnce,
            )
            .unwrap();
        assert_eq!(
            wait.await.unwrap().unwrap(),
            ToolApprovalDecision::AllowOnce
        );
        assert_eq!(
            manager
                .resolve(
                    &request_id,
                    &call_id,
                    &approval_id,
                    ToolApprovalDecision::Deny
                )
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
    }

    #[tokio::test]
    async fn cancelling_approval_removes_the_pending_authorization() {
        let manager = ToolApprovalManager::new();
        let tool = fake("test.cancel", json!({"type":"object"}));
        let descriptor = tool.descriptor();
        let context = ToolContext {
            conversation_id: "conversation".into(),
            assistant_message_id: "assistant".into(),
            request_id: "request".into(),
            call_id: "call".into(),
        };
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(manager
            .request(&context, &descriptor, Vec::new(), &cancel, |_| {})
            .await
            .is_err());
        assert!(manager.pending.lock().unwrap().is_empty());
    }

    #[test]
    fn normalize_arguments_strips_optional_nulls_and_coerces_scalars_and_enums() {
        let schema = json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "minLength": 1},
                "limit": {"type": "integer", "minimum": 1, "maximum": 10},
                "strict": {"type": "boolean"},
                "range": {"type": "string", "enum": ["day", "week", "month"]},
                "cursor": {"type": "string"}
            },
            "required": ["query"],
            "additionalProperties": false
        });
        let mut args = json!({
            "query": "rust",
            "limit": "5",
            "strict": "TRUE",
            "range": "WEEK",
            "cursor": null
        });
        normalize_arguments(&schema, &mut args);
        assert!(args.get("cursor").is_none());
        assert_eq!(args["limit"], 5);
        assert_eq!(args["strict"], true);
        assert_eq!(args["range"], "week");
        assert!(validate_arguments(&schema, &args).is_ok());

        // Whole float `4.0` coerces to integer `4`.
        let mut float_args = json!({"query": "rust", "limit": 4.0});
        normalize_arguments(&schema, &mut float_args);
        assert_eq!(float_args["limit"], 4);
        assert!(validate_arguments(&schema, &float_args).is_ok());

        // Required `null` is preserved so validation reports the real failure.
        let mut req_null = json!({"query": null});
        normalize_arguments(&schema, &mut req_null);
        assert!(validate_arguments(&schema, &req_null).is_err());

        // Empty tool argument payloads parse cleanly as `{}`.
        assert_eq!(parse_tool_arguments_json("   ").unwrap(), json!({}));
    }

    #[test]
    fn resolve_model_tool_name_supports_wire_name_raw_name_and_custom_hint() {
        struct HintedTool(ToolDescriptor);
        #[async_trait]
        impl AgentTool for HintedTool {
            fn descriptor(&self) -> ToolDescriptor {
                self.0.clone()
            }
            fn wire_name_hint(&self) -> Option<String> {
                Some("mcp_search_docs_1234567890".into())
            }
            async fn execute(
                &self,
                _context: ToolContext,
                _arguments: Value,
                _cancel: CancellationToken,
            ) -> AppResult<ToolOutput> {
                unreachable!()
            }
        }
        let registry = ToolRegistry::new();
        registry
            .register(fake("web.search", json!({"type":"object"})))
            .unwrap();
        registry
            .register(Arc::new(HintedTool(ToolDescriptor {
                name: "mcp.srv1.abcdef0123456789".into(),
                description: "MCP docs".into(),
                input_schema: json!({"type":"object"}),
                permission: "mcp.call".into(),
                target: "srv1".into(),
                outbound_fields: Vec::new(),
                result_destination: "model".into(),
                timeout: Duration::from_secs(5),
                max_result_bytes: 1024,
            })))
            .unwrap();

        assert_eq!(
            registry
                .resolve_model_tool_name("mc_web_search")
                .unwrap()
                .descriptor
                .name,
            "web.search"
        );
        assert_eq!(
            registry
                .resolve_model_tool_name("web.search")
                .unwrap()
                .descriptor
                .name,
            "web.search"
        );
        assert_eq!(
            registry
                .resolve_model_tool_name("web_search")
                .unwrap()
                .descriptor
                .name,
            "web.search"
        );
        assert_eq!(
            registry
                .resolve_model_tool_name("mcp_search_docs_1234567890")
                .unwrap()
                .descriptor
                .name,
            "mcp.srv1.abcdef0123456789"
        );
        assert_eq!(
            registry
                .resolve_model_tool_name("mcp.srv1.abcdef0123456789")
                .unwrap()
                .descriptor
                .name,
            "mcp.srv1.abcdef0123456789"
        );
    }

    fn base_descriptor(name: &str) -> ToolDescriptor {
        ToolDescriptor {
            name: name.into(),
            description: "Test-only tool".into(),
            input_schema: json!({"type":"object"}),
            permission: "Explicit test approval".into(),
            target: "local fake service".into(),
            outbound_fields: Vec::new(),
            result_destination: "current model request".into(),
            timeout: Duration::from_secs(2),
            max_result_bytes: 1024,
        }
    }

    #[test]
    fn failure_category_strings_and_protocol_logging_cover_all_variants() {
        let categories = [
            ToolFailureCategory::ProtocolFinishReason,
            ToolFailureCategory::JsonParse,
            ToolFailureCategory::UnknownTool,
            ToolFailureCategory::SchemaValidation,
            ToolFailureCategory::PrecheckRejected,
            ToolFailureCategory::GuideGate,
            ToolFailureCategory::Timeout,
            ToolFailureCategory::UpstreamError,
            ToolFailureCategory::ExecutionError,
        ];
        for category in categories {
            assert!(!category.as_str().is_empty());
        }
        assert_eq!(ToolFailureCategory::Timeout.as_str(), "timeout");
        for protocol in [
            None,
            Some(Protocol::OpenAiChat),
            Some(Protocol::OpenAiResponses),
            Some(Protocol::Anthropic),
            Some(Protocol::Gemini),
        ] {
            log_tool_failure("tool", protocol, ToolFailureCategory::Timeout, false);
        }
    }

    #[test]
    fn descriptor_validation_rejects_every_boundary_violation() {
        let mut invalid_names = vec![String::new(), "a".repeat(65), "bad name".into()];
        invalid_names.push("bad/name".into());
        for name in invalid_names {
            let mut descriptor = base_descriptor(&name);
            descriptor.description = "valid".into();
            assert_eq!(
                validate_descriptor(&descriptor).unwrap_err().kind,
                crate::contract::ErrorKind::Invalid
            );
        }

        let mut descriptor = base_descriptor("valid.tool");
        descriptor.description = "   ".into();
        assert!(validate_descriptor(&descriptor).is_err());
        descriptor.description = "a".repeat(8_193);
        assert!(validate_descriptor(&descriptor).is_err());

        let mut descriptor = base_descriptor("valid.tool");
        descriptor.permission = " ".into();
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.target = String::new();
        assert!(validate_descriptor(&descriptor).is_err());

        let mut descriptor = base_descriptor("valid.tool");
        descriptor.result_destination = String::new();
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.timeout = Duration::ZERO;
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.max_result_bytes = 0;
        assert!(validate_descriptor(&descriptor).is_err());

        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!([]);
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({"type":"object","description":"a".repeat(33_000)});
        assert!(validate_descriptor(&descriptor).is_err());

        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({"type":"object","pattern":"x"});
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({"type":"weird"});
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({"type":"object","required":[1]});
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({"type":"object","properties":[]});
        assert!(validate_descriptor(&descriptor).is_err());
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({"type":"object","additionalProperties":{}});
        assert!(validate_descriptor(&descriptor).is_err());

        // Array and scalar schema nodes are accepted as schema fragments.
        let mut descriptor = base_descriptor("valid.tool");
        descriptor.input_schema = json!({
            "type":"object",
            "properties":{
                "list":{"type":"array","items":[{"type":"string"}]},
                "scalar":"boolean"
            }
        });
        assert!(validate_descriptor(&descriptor).is_ok());
    }

    #[test]
    fn schema_validation_covers_types_bounds_const_enum_and_arrays() {
        assert_eq!(
            validate_arguments(&json!("not-an-object"), &json!({}))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        let typed = json!({
            "type":"object",
            "properties":{
                "s":{"type":"string","minLength":1,"maxLength":3},
                "n":{"type":"number","minimum":1.0,"maximum":5.0},
                "i":{"type":"integer"},
                "b":{"type":"boolean"},
                "z":{"type":"null"},
                "arr":{"type":"array","minItems":1,"maxItems":2,"items":{"type":"integer"}}
            },
            "minProperties":1,
            "maxProperties":6
        });
        assert!(validate_arguments(&typed, &json!({
            "s":"abc","n":2.5,"i":2,"b":true,"z":null,"arr":[1,2]
        })).is_ok());
        assert!(validate_arguments(&typed, &json!({"s":"abcd"})).is_err());
        assert!(validate_arguments(&typed, &json!({"s":""})).is_err());
        assert!(validate_arguments(&typed, &json!({"n":0.5})).is_err());
        assert!(validate_arguments(&typed, &json!({"n":5.5})).is_err());
        assert!(validate_arguments(&typed, &json!({"i":2.5})).is_err());
        assert!(validate_arguments(&typed, &json!({"b":"true"})).is_err());
        assert!(validate_arguments(&typed, &json!({"z":false})).is_err());
        assert!(validate_arguments(&typed, &json!({"arr":[]})).is_err());
        assert!(validate_arguments(&typed, &json!({"arr":[1,2,3]})).is_err());
        assert!(validate_arguments(&typed, &json!({"arr":[1,"two"]})).is_err());
        assert!(validate_arguments(&typed, &json!({})).is_err());
        assert!(validate_arguments(
            &json!({"type":"object","maxProperties":1}),
            &json!({"a":1,"b":2})
        )
        .is_err());

        assert!(validate_arguments(
            &json!({"type":"string","enum":["a","b"]}),
            &json!("c")
        )
        .is_err());
        assert!(validate_arguments(
            &json!({"const":"fixed"}),
            &json!("other")
        )
        .is_err());
        assert!(validate_arguments(
            &json!({"type":"object","additionalProperties":false,"properties":{"a":{}}}),
            &json!({"b":1})
        )
        .is_err());
        // Unknown declared types never match a value.
        assert!(validate_arguments(&json!({"type":"weird"}), &json!("x")).is_err());
        // Malformed child schema reaches validation and reports invalid.
        assert!(validate_arguments(
            &json!({"type":"object","properties":{"a":42}}),
            &json!({"a":"x"})
        )
        .is_err());
        // A schema with no type still validates enum/const and accepts nested scalars.
        assert!(validate_arguments(
            &json!({"type":"object","properties":{"a":{},"b":{}}}),
            &json!({"a":"x","b":null})
        )
        .is_ok());
    }

    #[test]
    fn normalization_covers_numbers_booleans_enums_arrays_and_non_objects() {
        let mut raw = json!({"a":"unchanged"});
        normalize_arguments(&json!(["not", "object"]), &mut raw);
        assert_eq!(raw, json!({"a":"unchanged"}));

        let schema = json!({
            "type":"object",
            "properties":{
                "int_bad":{"type":"integer"},
                "int_ok":{"type":"integer"},
                "int_float_bad":{"type":"integer"},
                "num_ok":{"type":"number"},
                "num_bad":{"type":"number"},
                "num_inf":{"type":"number"},
                "bool_false":{"type":"boolean"},
                "bool_bad":{"type":"boolean"},
                "enum_exact":{"type":"string","enum":["Day","Week"]},
                "enum_ambiguous":{"type":"string","enum":["Day","DAY"]},
                "enum_pad":{"type":"string","enum":["week","month"]},
                "list":{"type":"array","items":{"type":"integer"}}
            },
            "required":["int_bad"]
        });
        let mut args = json!({
            "int_bad":"nope",
            "int_ok":" 12 ",
            "int_float_bad":4.5,
            "num_ok":"3.5",
            "num_bad":"nope",
            "num_inf":"NaN",
            "bool_false":" False ",
            "bool_bad":"maybe",
            "enum_exact":"Day",
            "enum_ambiguous":"day",
            "enum_pad":" week ",
            "list":[1,"2","bad"]
        });
        normalize_arguments(&schema, &mut args);
        assert_eq!(args["int_bad"], "nope");
        assert_eq!(args["int_ok"], 12);
        assert_eq!(args["int_float_bad"], 4.5);
        assert_eq!(args["num_ok"], 3.5);
        assert_eq!(args["num_bad"], "nope");
        assert_eq!(args["num_inf"], "NaN");
        assert_eq!(args["bool_false"], false);
        assert_eq!(args["bool_bad"], "maybe");
        assert_eq!(args["enum_exact"], "Day");
        assert_eq!(args["enum_ambiguous"], "day");
        assert_eq!(args["enum_pad"], "week");
        assert_eq!(args["list"][0], 1);
        assert_eq!(args["list"][1], 2);
        assert_eq!(args["list"][2], "bad");

        // A schema without properties leaves values untouched.
        let mut plain = json!({"value": null});
        normalize_arguments(&json!({"type":"object"}), &mut plain);
        assert_eq!(plain, json!({"value": null}));
    }

    #[test]
    fn registry_unregister_list_and_unknown_lookup_paths() {
        let registry = ToolRegistry::new();
        registry
            .register(fake("beta.tool", json!({"type":"object"})))
            .unwrap();
        registry
            .register(fake("alpha.tool", json!({"type":"object"})))
            .unwrap();
        let listed: Vec<_> = registry
            .list()
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(listed, vec!["alpha.tool", "beta.tool"]);

        assert!(registry
            .resolve_wire_name("mc_missing")
            .err()
            .unwrap()
            .message
            .contains("unknown tool"));
        assert!(registry
            .resolve_model_tool_name("missing")
            .err()
            .unwrap()
            .message
            .contains("unknown tool"));
        assert!(registry
            .definitions_for(&["alpha.tool".into(), "missing".into()])
            .is_err());

        let removed = registry.unregister("alpha.tool").unwrap();
        assert_eq!(removed.unwrap().descriptor.name, "alpha.tool");
        assert!(registry.unregister("alpha.tool").unwrap().is_none());
        registry.unregister_prefix("beta.").unwrap();
        assert!(registry.list().unwrap().is_empty());
    }

    #[test]
    fn registry_rejects_long_aliases_and_invalid_wire_hints() {
        let registry = ToolRegistry::new();
        let long_name = "a".repeat(62);
        assert_eq!(
            registry
                .register(fake(&long_name, json!({"type":"object"})))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        struct BadHint(String);
        #[async_trait]
        impl AgentTool for BadHint {
            fn descriptor(&self) -> ToolDescriptor {
                base_descriptor("hinted.tool")
            }
            fn wire_name_hint(&self) -> Option<String> {
                Some(self.0.clone())
            }
            async fn execute(
                &self,
                _context: ToolContext,
                _arguments: Value,
                _cancel: CancellationToken,
            ) -> AppResult<ToolOutput> {
                unreachable!()
            }
        }
        for hint in vec![
            String::new(),
            "bad hint".into(),
            "bad/hint".into(),
            "a".repeat(65),
        ] {
            assert_eq!(
                registry
                    .register(Arc::new(BadHint(hint)))
                    .unwrap_err()
                    .kind,
                crate::contract::ErrorKind::Invalid
            );
        }
        registry
            .register(Arc::new(BadHint("custom_hint".into())))
            .unwrap();
        // A raw protocol alias resolves through the custom-hint fallback when unambiguous.
        assert_eq!(
            registry
                .resolve_model_tool_name("mc_hinted_tool")
                .unwrap()
                .descriptor
                .name,
            "hinted.tool"
        );
        assert!(registry
            .resolve_model_tool_name(&"d".repeat(62))
            .is_err());
    }

    #[test]
    fn registry_ambiguous_aliases_and_long_model_names_fail_cleanly() {
        struct Hinted(ToolDescriptor, &'static str);
        #[async_trait]
        impl AgentTool for Hinted {
            fn descriptor(&self) -> ToolDescriptor {
                self.0.clone()
            }
            fn wire_name_hint(&self) -> Option<String> {
                Some(self.1.to_owned())
            }
            async fn execute(
                &self,
                _context: ToolContext,
                _arguments: Value,
                _cancel: CancellationToken,
            ) -> AppResult<ToolOutput> {
                unreachable!()
            }
        }
        let registry = ToolRegistry::new();
        registry
            .register(Arc::new(Hinted(base_descriptor("first.tool"), "hint_one")))
            .unwrap();
        registry
            .register(Arc::new(Hinted(base_descriptor("second.tool"), "hint_two")))
            .unwrap();
        // Neither raw descriptor name nor alias matches these hints, so they fail.
        assert!(registry.resolve_model_tool_name("mc_unknown_tool").is_err());

        let long_name = "b".repeat(62);
        registry
            .register(Arc::new(Hinted(
                base_descriptor(&long_name),
                "hint_three",
            )))
            .unwrap();
        assert!(registry.resolve_model_tool_name(&long_name).is_ok());

        // Two tools whose normalized aliases collide make the `mc_` fallback ambiguous.
        let ambiguous = ToolRegistry::new();
        ambiguous
            .register(Arc::new(Hinted(base_descriptor("a.b"), "hint_x")))
            .unwrap();
        ambiguous
            .register(Arc::new(Hinted(base_descriptor("a-b"), "hint_y")))
            .unwrap();
        assert!(ambiguous.resolve_model_tool_name("mc_a_b").is_err());
    }

    #[test]
    fn poisoned_registry_locks_surface_internal_errors() {
        let registry = ToolRegistry::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = registry.tools.write().unwrap();
            panic!("poison registry");
        }));
        assert_eq!(
            registry
                .register(fake("new.tool", json!({"type":"object"})))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            registry.definitions_for(&[]).unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            registry.resolve_wire_name("x").err().unwrap().kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            registry
                .resolve_model_tool_name("x")
                .err()
                .unwrap()
                .kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            registry.unregister("x").err().unwrap().kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            registry.unregister_prefix("x").unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            registry.list().unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );
    }

    #[tokio::test]
    async fn approval_receiver_drop_and_poisoned_locks_are_reported() {
        let manager = Arc::new(ToolApprovalManager::new());
        let tool = fake("test.drop", json!({"type":"object"}));
        let descriptor = tool.descriptor();
        let context = ToolContext {
            conversation_id: "conversation".into(),
            assistant_message_id: "assistant".into(),
            request_id: "request".into(),
            call_id: "call".into(),
        };
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let manager_for_wait = manager.clone();
        let context_for_wait = context.clone();
        let descriptor_for_wait = descriptor.clone();
        let handle = tokio::spawn(async move {
            manager_for_wait
                .request(
                    &context_for_wait,
                    &descriptor_for_wait,
                    Vec::new(),
                    &CancellationToken::new(),
                    |event| sender.send(event).unwrap(),
                )
                .await
        });
        let Some(ChatEvent::ToolApprovalRequired {
            approval_id,
            request_id,
            call_id,
            ..
        }) = receiver.recv().await
        else {
            panic!("approval event was not emitted");
        };
        handle.abort();
        let _ = handle.await;
        assert_eq!(
            manager
                .resolve(
                    &request_id,
                    &call_id,
                    &approval_id,
                    ToolApprovalDecision::Deny,
                )
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );

        // Poison the pending mutex and confirm every locked operation reports Internal.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = manager.pending.lock().unwrap();
            panic!("poison approvals");
        }));
        assert_eq!(
            manager
                .resolve(
                    &request_id,
                    &call_id,
                    &approval_id,
                    ToolApprovalDecision::Deny,
                )
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            manager
                .request(&context, &descriptor, Vec::new(), &CancellationToken::new(), |_| {})
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Internal
        );
    }

    #[tokio::test]
    async fn approval_lock_poisoned_while_waiting_is_reported_on_completion() {
        let manager = Arc::new(ToolApprovalManager::new());
        let tool = fake("test.late_poison", json!({"type":"object"}));
        let descriptor = tool.descriptor();
        let context = ToolContext {
            conversation_id: "conversation".into(),
            assistant_message_id: "assistant".into(),
            request_id: "request".into(),
            call_id: "call".into(),
        };
        let cancel = CancellationToken::new();
        let cancel_for_wait = cancel.clone();
        let manager_for_wait = manager.clone();
        let context_for_wait = context.clone();
        let descriptor_for_wait = descriptor.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let handle = tokio::spawn(async move {
            manager_for_wait
                .request(
                    &context_for_wait,
                    &descriptor_for_wait,
                    Vec::new(),
                    &cancel_for_wait,
                    |event| sender.send(event).unwrap(),
                )
                .await
        });
        assert!(receiver.recv().await.is_some());
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = manager.pending.lock().unwrap();
            panic!("poison pending");
        }));
        cancel.cancel();
        assert_eq!(
            handle.await.unwrap().unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );
    }

    #[tokio::test]
    async fn fake_tool_executes_and_registered_tool_delegates() {
        let tool = fake("exec.tool", json!({"type":"object"}));
        let output = tool
            .execute(
                ToolContext {
                    conversation_id: "c".into(),
                    assistant_message_id: "a".into(),
                    request_id: "r".into(),
                    call_id: "k".into(),
                },
                json!({"hello":"world"}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(output.summary, "fake execution");
        assert!(output.content.contains("hello"));

        let registry = ToolRegistry::new();
        registry.register(tool).unwrap();
        let resolved = registry.resolve_wire_name("mc_exec_tool").unwrap();
        assert_eq!(resolved.definition().name, "mc_exec_tool");
        resolved
            .precheck(
                &ToolContext {
                    conversation_id: "c".into(),
                    assistant_message_id: "a".into(),
                    request_id: "r".into(),
                    call_id: "k".into(),
                },
                &json!({}),
            )
            .unwrap();
        let result = resolved
            .execute(
                ToolContext {
                    conversation_id: "c".into(),
                    assistant_message_id: "a".into(),
                    request_id: "r".into(),
                    call_id: "k".into(),
                },
                json!({}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.summary, "fake execution");
    }

    #[test]
    fn normalize_and_validate_cover_scalar_coercion_enum_const_and_array_edges() {
        let schema = json!({
            "type": "object",
            "properties": {
                "intVal": {"type": "integer"},
                "numVal": {"type": "number"},
                "boolVal": {"type": "boolean"},
                "enumVal": {"type": "string", "enum": ["alpha", "beta"]},
                "typedArr": {"type": "array", "items": {"type": "integer"}},
                "plainArr": {"type": "array"}
            }
        });
        let mut args = json!({
            "intVal": 4.5,
            "numVal": " 2.5 ",
            "boolVal": "false",
            "enumVal": "ALPHA",
            "typedArr": ["3", 4.5],
            "plainArr": [1, true]
        });
        normalize_arguments(&schema, &mut args);
        assert_eq!(args["intVal"], 4.5);
        assert_eq!(args["numVal"], 2.5);
        assert_eq!(args["boolVal"], false);
        assert_eq!(args["enumVal"], "alpha");
        assert_eq!(args["typedArr"], json!([3, 4.5]));
        assert_eq!(args["plainArr"], json!([1, true]));

        let mut more = json!({
            "intVal": true,
            "numVal": "NaN",
            "boolVal": "maybe",
            "enumVal": "beta"
        });
        normalize_arguments(&schema, &mut more);
        assert_eq!(more["intVal"], true);
        assert_eq!(more["numVal"], "NaN");
        assert_eq!(more["boolVal"], "maybe");
        assert_eq!(more["enumVal"], "beta");

        let mut integer_int = json!({"intVal": 5});
        normalize_arguments(&schema, &mut integer_int);
        assert_eq!(integer_int["intVal"], 5);

        let mut non_enum = json!({"enumVal": "gamma"});
        normalize_arguments(&schema, &mut non_enum);
        assert_eq!(non_enum["enumVal"], "gamma");

        let mut string_int = json!({"intVal": " 7 "});
        normalize_arguments(&schema, &mut string_int);
        assert_eq!(string_int["intVal"], 7);

        let weird_schema = json!({"type": "weird"});
        let err = validate_schema_value(&weird_schema, &json!("x"), "arguments").unwrap_err();
        assert!(err.message.contains("must be weird"));

        let const_schema = json!({"type": "string", "const": "fixed"});
        assert!(validate_schema_value(&const_schema, &json!("fixed"), "arguments").is_ok());
        let err = validate_schema_value(&const_schema, &json!("other"), "arguments").unwrap_err();
        assert!(err.message.contains("does not match its required value"));

        let array_schema = json!({
            "type": "array",
            "items": {"type": "string", "minLength": 2}
        });
        assert!(validate_schema_value(&array_schema, &json!(["ok", "good"]), "arguments").is_ok());
        let err =
            validate_schema_value(&array_schema, &json!(["ok", "x"]), "arguments").unwrap_err();
        assert!(err.message.contains("arguments[1]"));
    }
}
