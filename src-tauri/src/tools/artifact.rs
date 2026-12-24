//! Built-in, conversation-scoped Artifact tools.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::contract::{
    AppError, AppResult, ArtifactEditProposalCreateInput, ArtifactEditTarget, ArtifactType,
};
use crate::repo;
use async_trait::async_trait;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[path = "drafts.rs"]
pub mod drafts;
#[path = "artifact_webapp.rs"]
mod webapp_read;
/// Optional top-level fields per artifact tool. Required fields are deliberately absent:
/// a `null` on a required field must survive normalization so schema/deserialization
/// reports the real validation failure instead of being silently dropped.
const CREATE_OPTIONAL: &[&str] = &["language", "changeSummary"];
const UPDATE_OPTIONAL: &[&str] = &["title", "changeSummary", "target", "apply"];
const PATCH_OPTIONAL: &[&str] = &["draftRevision", "changeSummary"];
/// Optional keys inside `artifact.update.target`; only `kind` is required.
const TARGET_OPTIONAL: &[&str] = &[
    "nodeId",
    "startLine",
    "endLine",
    "paragraphIndex",
    "occurrence",
    "headingPath",
    "previewText",
];

/// Removes explicit `null` values on optional fields. Unknown keys are left untouched
/// so `additionalProperties: false` / `deny_unknown_fields` still reject them.
fn strip_null_optional(obj: &mut serde_json::Map<String, Value>, optional: &[&str]) {
    for key in optional {
        if obj.get(*key).is_some_and(Value::is_null) {
            obj.remove(*key);
        }
    }
}

/// Models often wrap JSON payloads in a Markdown fence or a line of prose. Returns the
/// JSON substring only when the text clearly is not bare JSON; otherwise leaves it alone.
fn strip_json_wrapper(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return None;
    }
    if let Some(after_fence) = trimmed.strip_prefix("```") {
        let body = after_fence.split_once('\n')?.1;
        let end = body.rfind("```")?;
        if end == 0 {
            return None;
        }
        return Some(body[..end].to_owned());
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    (end > start).then(|| trimmed[start..=end].to_owned())
}

/// Replaces a JSON-encoded string with the parsed value (e.g. `props` sent as a string).
fn coerce_json_string(obj: &mut serde_json::Map<String, Value>, key: &str) {
    if let Some(Value::String(text)) = obj.get(key) {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            obj.insert(key.to_owned(), parsed);
        }
    }
}

pub(crate) fn normalize_fields(name: &str, args: &mut Value) {
    let Some(obj) = args.as_object_mut() else {
        return;
    };
    match name {
        "artifact.create" => {
            strip_null_optional(obj, CREATE_OPTIONAL);
            let json_payload = matches!(
                obj.get("type").and_then(Value::as_str),
                Some("composition" | "chart")
            );
            if let Some(content) = obj.get_mut("content") {
                if content.is_object() && json_payload {
                    *content = Value::String(content.to_string());
                }
                if json_payload {
                    if let Some(Value::String(text)) = obj.get("content") {
                        if let Some(unwrapped) = strip_json_wrapper(text) {
                            obj.insert("content".into(), Value::String(unwrapped));
                        }
                    }
                }
            }
        }
        "artifact.update" => {
            strip_null_optional(obj, UPDATE_OPTIONAL);
            if let Some(Value::String(text)) = obj.get("content") {
                if text.trim_start().starts_with("```") {
                    if let Some(unwrapped) = strip_json_wrapper(text) {
                        obj.insert("content".into(), Value::String(unwrapped));
                    }
                }
            }
            if let Some(target) = obj.get_mut("target").and_then(Value::as_object_mut) {
                for key in TARGET_OPTIONAL {
                    if target.get(*key).is_some_and(Value::is_null) {
                        target.remove(*key);
                    }
                }
            }
        }
        "artifact.patch" => {
            strip_null_optional(obj, PATCH_OPTIONAL);
            if let Some(operations) = obj.get_mut("operations").and_then(Value::as_array_mut) {
                for op in operations.iter_mut().filter_map(Value::as_object_mut) {
                    for key in ["props", "theme", "layout"] {
                        coerce_json_string(op, key);
                    }
                    if let Some(Value::String(position)) = op.get_mut("position") {
                        *position = position.to_ascii_lowercase();
                    }
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn fingerprint(name: &str, args: &Value) -> AppResult<String> {
    input_hash(&json!([name, args]))
}

/// Why an artifact call failed, in terms the model can act on. Raw validation details
/// stay in the tool exchange and are never persisted as UI summaries.
pub(crate) struct Failure {
    pub code: &'static str,
    pub user: &'static str,
    pub next: &'static str,
}

pub(crate) fn classify(error: &AppError) -> Failure {
    let detail = error.message.as_str();
    let (code, user, next) = if detail.contains("guide required") {
        (
            "guide_required",
            "先去阅读作品使用指南，稍后会继续。",
            "Call artifact.guide with the type named in the diagnostic, then repeat the same artifact call with the same arguments.",
        )
    } else if detail.contains("网页产物只能通过已确认的目录导入")
        || detail.contains("网页产物文件只读")
    {
        (
            "imported_output_read_only",
            "导入的网页产物为只读，请重新导入以更新。",
            "Do not retry generic writes or split the manifest into text patches. Use artifact.read for bounded metadata or one explicit file; replacing files requires the user's confirmed native directory import.",
        )
    } else if detail.contains("64 KiB") || detail.contains("2 MiB") {
        (
            "too_large",
            "一次生成的内容太多，请分成几部分。",
            "Split the work: create the main sections first, then add the rest with artifact.patch in smaller batches.",
        )
    } else if detail.contains("identical rejected input") {
        (
            "repeated",
            "这次输入与上一次失败时相同。",
            "Change the field named in the diagnostic or use a different approach; do not resend the same arguments.",
        )
    } else if detail.contains("changed since")
        || detail.contains("草稿已更新")
        || detail.contains("hash mismatch")
        || detail.contains("已变化")
    {
        (
            "stale",
            "作品已更新，请按最新内容重试。",
            "Call artifact.read (view \"outline\" for compositions) and retry with the baseVersionId / draftRevision it returns.",
        )
    } else if detail.contains("use artifact.patch") {
        (
            "wrong_tool",
            "组合页面需要用编排方式修改。",
            "Call artifact.patch with operations instead of artifact.update; only patch preserves composition components.",
        )
    } else if detail.contains("draft base mismatch") {
        (
            "draft_base",
            "草稿的版本标记不对，这次操作未完成。",
            "For a composition staged earlier in this turn pass baseVersionId \"draft\" with the same artifactId; once it is saved use the versionId from artifact.read.",
        )
    } else if detail.contains("draft too large")
        || detail.contains("512 KiB")
        || detail.contains("use the source panel")
    {
        (
            "read_too_large",
            "作品内容太多，这次没有完整读取。",
            "Read with view \"outline\", or view \"component\" plus componentId, instead of the full content.",
        )
    } else if detail.contains("patch requires an active composition") {
        (
            "not_composition",
            "只有组合页面支持编排修改。",
            "artifact.patch only applies to composition works; edit this type with artifact.update.",
        )
    } else if detail.contains("component missing") {
        (
            "component_missing",
            "找不到要查看的组件。",
            "Call artifact.read with view \"outline\" and use a componentId from its components list.",
        )
    } else if detail.contains("belongs to another conversation") {
        (
            "other_conversation",
            "这个作品不属于当前对话。",
            "This artifact belongs to another conversation; call artifact.list to see the current conversation's works.",
        )
    } else if detail.contains("may be quoted")
        || detail.contains("invalid excerpt")
        || detail.contains("invalid message id")
    {
        (
            "excerpt",
            "对话摘录的参数有误。",
            "ChatSnapshot messageIds must be completed user or assistant messages of this conversation; otherwise pass messages [{role, text}].",
        )
    } else if detail.contains("invalid JSON") {
        (
            "json",
            "内容的 JSON 格式有误，这次没有保存。",
            "Return one complete JSON document: balanced braces, double-quoted keys and strings, no trailing text.",
        )
    } else if error.kind == crate::contract::ErrorKind::NotFound {
        (
            "not_found",
            "找不到要操作的作品或版本。",
            "Call artifact.list, then artifact.read, and use the artifactId / versionId they return.",
        )
    } else if detail.contains("delta")
        || detail.contains("series")
        || detail.contains("columns")
        || detail.contains("rows")
        || detail.contains("chart")
    {
        (
            "invalid_chart",
            "图表或数据格式有误，这次没有保存。",
            "Fix the field named in the diagnostic and retry.",
        )
    } else if detail.contains("layout") || detail.contains("composition") {
        (
            "invalid_layout",
            "部分内容无法排版，这次没有保存。",
            "Fix the field named in the diagnostic and retry.",
        )
    } else {
        (
            "invalid_arguments",
            "有些内容格式不符合要求，这次操作未完成。",
            "Fix the field named in the diagnostic and retry.",
        )
    };
    Failure { code, user, next }
}

pub(crate) fn feedback(error: &AppError) -> (&'static str, String) {
    let failure = classify(error);
    if failure.code == "guide_required" {
        let key = error
            .message
            .split('"')
            .nth(1)
            .unwrap_or("the work's type");
        return (
            failure.user,
            format!(
                "Nothing was saved: the usage guide for this artifact type has not been read in this conversation. Call artifact.guide with type \"{key}\" now, then repeat the same artifact call with the same arguments (this one time, an unchanged repeat is expected and allowed)."
            ),
        );
    }
    let detail: String = error
        .message
        .chars()
        .filter(|c| !c.is_control())
        .take(220)
        .collect();
    (
        failure.user,
        format!(
            "Validation failed before saving (code: {}). Diagnostic data only: {}. {}. Correct the failing field, then retry the intended work. Never resend unchanged inputs, create test artifacts, or expose technical details to the user.",
            failure.code,
            serde_json::json!(detail),
            failure.next
        ),
    )
}

const MAX_READ_BYTES: usize = 512 * 1024;
const MAX_GUIDE_BYTES: usize = 64 * 1024;

/// Bump whenever the guides under `skills/artifact/` change in a way models must re-read.
/// A conversation's "already read" record is only valid for the current version.
pub const GUIDE_VERSION: u32 = 4;
/// Per request, the gate rejects at most this many unread writes before letting a call through,
/// so a model that ignores the instruction can never loop forever.
const GUIDE_BLOCKS_PER_REQUEST: u32 = 2;

const GUIDE_INDEX: &str = include_str!("../../skills/artifact/index.md");
const GUIDE_COMMON: &str = include_str!("../../skills/artifact/common.md");
const GUIDE_COMPOSITION: &str = include_str!("../../skills/artifact/composition.md");
const GUIDE_CHART: &str = include_str!("../../skills/artifact/chart.md");
const GUIDE_HTML: &str = include_str!("../../skills/artifact/html.md");
const GUIDE_SVG: &str = include_str!("../../skills/artifact/svg.md");
const GUIDE_MARKDOWN: &str = include_str!("../../skills/artifact/markdown.md");
const GUIDE_CODE: &str = include_str!("../../skills/artifact/code.md");

/// Short index that goes into the system prompt; the full guides are fetched on demand.
pub fn guide_index() -> &'static str {
    GUIDE_INDEX
}

fn type_key(artifact_type: ArtifactType) -> &'static str {
    match artifact_type {
        ArtifactType::Markdown => "markdown",
        ArtifactType::Code => "code",
        ArtifactType::Html => "html",
        ArtifactType::Svg => "svg",
        ArtifactType::Chart => "chart",
        ArtifactType::Composition => "composition",
        ArtifactType::Image => "image",
        ArtifactType::Sheet => "sheet",
        ArtifactType::Slides => "slides",
        ArtifactType::WebApp => "webapp",
        ArtifactType::Custom(_) => "custom",
    }
}

fn type_guide(artifact_type: ArtifactType) -> &'static str {
    match artifact_type {
        ArtifactType::Markdown => GUIDE_MARKDOWN,
        ArtifactType::Code => GUIDE_CODE,
        ArtifactType::Html => GUIDE_HTML,
        ArtifactType::Svg => GUIDE_SVG,
        ArtifactType::Chart => GUIDE_CHART,
        ArtifactType::Composition => GUIDE_COMPOSITION,
        ArtifactType::Image => "Image artifact stores versioned PNG/raster metadata and generation parameters.",
        ArtifactType::Sheet => "Sheet artifact stores multi-tab tabular cells, column types, and pivot definitions.",
        ArtifactType::Slides => "Slides artifact stores ordered presentation pages, editable shapes, speaker notes, and scripts.",
        ArtifactType::WebApp => "Imported website artifact is read-only. Its content is a file manifest, not source code. Only the user's confirmed directory import can create or replace its files; generic artifact writes are rejected.",
        ArtifactType::Custom(_) => "Custom artifact stores JSON fields rendered only by a whitelisted declarative local renderer (no scripts).",
    }
}

/// Full text returned by `artifact.guide`: the common rules plus the type's guide.
fn guide_text(artifact_type: ArtifactType) -> String {
    format!("{GUIDE_COMMON}\n\n---\n\n{}", type_guide(artifact_type))
}

/// Conversation-scoped record of which guides were read. Memory only: nothing is persisted,
/// so a restart simply asks the model to read again.
#[derive(Default)]
pub(crate) struct GuideLedger {
    state: Mutex<LedgerState>,
}

#[derive(Default)]
struct LedgerState {
    /// (conversation id, type key) -> guide version that was read.
    read: HashMap<(String, &'static str), u32>,
    /// request id -> number of unread writes already rejected in that request.
    blocked: HashMap<String, u32>,
}

impl GuideLedger {
    fn mark_read(&self, conversation_id: &str, artifact_type: ArtifactType) {
        if let Ok(mut state) = self.state.lock() {
            state.read.insert(
                (conversation_id.to_owned(), type_key(artifact_type)),
                GUIDE_VERSION,
            );
        }
    }

    fn check(
        &self,
        conversation_id: &str,
        request_id: &str,
        artifact_type: ArtifactType,
        tool: &str,
    ) -> AppResult<()> {
        let Ok(mut state) = self.state.lock() else {
            return Ok(());
        };
        let key = type_key(artifact_type);
        if state.read.get(&(conversation_id.to_owned(), key)) == Some(&GUIDE_VERSION) {
            return Ok(());
        }
        if state.blocked.len() > 256 {
            state.blocked.clear();
        }
        let blocked = state.blocked.entry(request_id.to_owned()).or_insert(0);
        if *blocked >= GUIDE_BLOCKS_PER_REQUEST {
            eprintln!("artifact guide gate released for type {key}: repeated unread writes");
            return Ok(());
        }
        *blocked += 1;
        Err(AppError::invalid(format!(
            "guide required: call artifact.guide with type \"{key}\" before {tool}, then repeat this call with the same arguments"
        )))
    }

    #[cfg(test)]
    fn mark_read_version(&self, conversation_id: &str, artifact_type: ArtifactType, version: u32) {
        self.state.lock().unwrap().read.insert(
            (conversation_id.to_owned(), type_key(artifact_type)),
            version,
        );
    }
}

/// True when the error is the "read the guide first" gate rather than a bad input.
pub(crate) fn is_guide_required(error: &AppError) -> bool {
    error.message.contains("guide required")
}

#[derive(Clone, Copy)]
enum Kind {
    Guide,
    List,
    Read,
    Create,
    Update,
    Patch,
}

struct ArtifactTool {
    kind: Kind,
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
    ledger: Arc<GuideLedger>,
    enforce_guide: bool,
}

/// Registers the artifact tools. Writes are gated on `artifact.guide` in production builds;
/// the crate's unit tests that exercise unrelated behaviour run ungated, and the gate itself is
/// covered by tests that use [`register_guarded`].
pub fn register(
    registry: &ToolRegistry,
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
) -> AppResult<()> {
    register_with(registry, db, data_dir, !cfg!(test))
}

/// Registers the tools with the guide gate enforced, whatever the build profile.
#[cfg(test)]
pub(crate) fn register_guarded(
    registry: &ToolRegistry,
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
) -> AppResult<()> {
    register_with(registry, db, data_dir, true)
}

fn register_with(
    registry: &ToolRegistry,
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
    enforce_guide: bool,
) -> AppResult<()> {
    let ledger = Arc::new(GuideLedger::default());
    for kind in [
        Kind::Guide,
        Kind::List,
        Kind::Read,
        Kind::Create,
        Kind::Update,
        Kind::Patch,
    ] {
        registry.register(Arc::new(ArtifactTool {
            kind,
            db: db.clone(),
            data_dir: data_dir.clone(),
            ledger: ledger.clone(),
            enforce_guide,
        }))?;
    }
    Ok(())
}

/// Adds `artifact.guide` to the tools offered for a turn whenever a writing artifact tool is
/// offered and the guide tool is registered. The guide is not user-selectable.
pub fn with_guide_tool(registry: &ToolRegistry, mut tools: Vec<String>) -> Vec<String> {
    let writes = tools
        .iter()
        .any(|t| matches!(t.as_str(), "artifact.create" | "artifact.update" | "artifact.patch"));
    if writes
        && !tools.iter().any(|t| t == "artifact.guide")
        && registry
            .definitions_for(&["artifact.guide".to_owned()])
            .is_ok()
    {
        tools.push("artifact.guide".to_owned());
    }
    tools
}

impl ArtifactTool {
    /// Rejects a write whose type guide has not been read in this conversation.
    fn check_guide(
        &self,
        conn: &Connection,
        context: &ToolContext,
        arguments: &Value,
    ) -> AppResult<()> {
        let Some(guarded) = self.guarded_type(conn, arguments) else {
            return Ok(());
        };
        let tool = match self.kind {
            Kind::Create => "artifact.create",
            Kind::Update => "artifact.update",
            _ => "artifact.patch",
        };
        self.ledger
            .check(&context.conversation_id, &context.request_id, guarded, tool)
    }
    /// The artifact type whose guide must have been read before this call may write, or `None`
    /// for reads and for calls whose target cannot be resolved (those fail normally later).
    fn guarded_type(&self, conn: &Connection, arguments: &Value) -> Option<ArtifactType> {
        match self.kind {
            Kind::Create => serde_json::from_value(arguments.get("type")?.clone()).ok(),
            Kind::Patch => Some(ArtifactType::Composition),
            Kind::Update => {
                let id = arguments.get("artifactId")?.as_str()?;
                let stored: String = conn
                    .query_row("SELECT type FROM artifacts WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })
                    .ok()?;
                serde_json::from_value(Value::String(stored)).ok()
            }
            Kind::Guide | Kind::List | Kind::Read => None,
        }
    }
    fn descriptor_for(&self) -> ToolDescriptor {
        let (name, description, permission, schema, max_result_bytes) = match self.kind {
            Kind::Guide => (
                "artifact.guide",
                "Read the usage guide for one artifact type: exact field formats, size and length limits, and task-specific examples of template traps and better choices. Required once per conversation before writing that type with artifact.create, artifact.update or artifact.patch.",
                "Read the built-in artifact guide",
                json!({
                    "type":"object",
                    "properties":{
                        "type":{"type":"string","enum":["markdown","code","html","svg","chart","composition"]}
                    },
                    "required":["type"],
                    "additionalProperties":false
                }),
                MAX_GUIDE_BYTES,
            ),
            Kind::List => (
                "artifact.list",
                "List this conversation's saved artifacts without loading their contents. Identify the intended work before editing; never infer its design from a title.",
                "Read local artifact metadata",
                json!({"type":"object","properties":{},"additionalProperties":false}),
                64 * 1024,
            ),
            Kind::Read => (
                "artifact.read",
                "Read current or historical content. Inspect surrounding structure and style before edits. For composition, view outline shows IDs and layout, component requires componentId, full includes private alternatives (only when requested). Imported webapps are read-only build output: default returns 100 file metadata entries, fileOffset pages the list, and path explicitly reads one file (text up to 64 KiB; binary metadata only).",
                "Read local artifact content",
                json!({
                    "type":"object",
                    "properties":{
                        "artifactId":{"type":"string","minLength":1,"maxLength":64},
                        "view":{"type":"string","enum":["outline","component","full"]},
                        "componentId":{"type":"string"},
                        "path":{"type":"string","minLength":1,"maxLength":1024},
                        "fileOffset":{"type":"integer","minimum":0,"maximum":2000},
                        "versionId":{"type":"string","minLength":1,"maxLength":64}
                    },
                    "required":["artifactId"],
                    "additionalProperties":false
                }),
                MAX_READ_BYTES,
            ),
            Kind::Create => (
                "artifact.create",
                "Create an artifact tailored to the user's task, avoiding generic filler, when the user asks for a standalone, durable, editable work. Call artifact.guide for the work's type first (once per conversation).",
                "Write a new local artifact version",
                json!({
                    "type":"object",
                    "properties":{
                        "type":{"type":"string","enum":["markdown","code","html","svg","chart","composition"]},
                        "title":{"type":"string","minLength":1,"maxLength":256},
                        "content":{"type":"string","description":"For composition or chart, send a JSON object or serialized JSON string as described in the type guide (artifact.guide). Keep content under 24000 characters (the whole call must stay under 64 KiB). For long reports create the main sections first, then add more with artifact.patch.","maxLength":24000},
                        "language":{"type":"string","maxLength":64},
                        "changeSummary":{"type":"string","maxLength":200}
                    },
                    "required":["type","title","content"],
                    "additionalProperties":false
                }),
                16 * 1024,
            ),
            Kind::Patch => (
                "artifact.patch",
                "Atomically edit a composition. Preserve unrelated components and theme. Batch all edits for this turn. put(id,name,type,props, optional parentId/beforeId/afterId/position to place directly), move/place(id,parentId?,beforeId?|afterId?|position:first/last), shelve(id), swap(id,with), setLayout(layout,tray), setTheme(theme), saveVariant(name), useVariant(name). v1 upgrades automatically for new operations.",
                "Write a local composition version",
                json!({"type":"object","properties":{
                    "artifactId":{"type":"string"},"baseVersionId":{"type":"string"},
                    "operations":{"type":"array","minItems":1,"maxItems":200,"items":{"type":"object","properties":{
                        "op":{"type":"string","enum":["put","place","move","shelve","swap","setLayout","setTheme","saveVariant","useVariant"]},
                        "id":{"type":"string"},"type":{"type":"string"},"name":{"type":"string"},"props":{"type":"object"},
                        "parentId":{"type":"string"},"beforeId":{"type":"string"},"afterId":{"type":"string"},
                        "position":{"type":"string","enum":["first","last"]},"with":{"type":"string"},
                        "theme":{"type":"object"},"layout":{"type":"object"},"tray":{"type":"array","items":{"type":"string"}}
                    },"required":["op"],"additionalProperties":false}},
                    "draftRevision":{"type":"integer","minimum":0},"changeSummary":{"type":"string"}
                },"required":["artifactId","baseVersionId","operations"],"additionalProperties":false}),
                256 * 1024,
            ),
            Kind::Update => (
                "artifact.update",
                "Update the current artifact version after reading it and passing its current baseVersionId. Match existing style outside requested changes. With target and apply=true, replaces only the targeted fragment and saves a new version directly (markdown / code). With target and no apply, creates a pending proposal for user preview instead.",
                "Write a new version or targeted proposal of a local artifact",
                json!({
                    "type":"object",
                    "properties":{
                        "artifactId":{"type":"string","minLength":1,"maxLength":64},
                        "baseVersionId":{"type":"string","minLength":1,"maxLength":64},
                        "content":{"type":"string","description":"New full content, or the replacement fragment when target is set. Keep content under 24000 characters.","maxLength":24000},
                        "title":{"type":"string","minLength":1,"maxLength":256},
                        "changeSummary":{"type":"string","maxLength":200},
                        "apply":{"type":"boolean","description":"Set true with target to save the targeted edit as a new version immediately instead of creating a proposal."},
                        "target":{
                            "type":"object",
                            "properties":{
                                "kind":{"type":"string","enum":["markdownParagraph","codeLines","compositionNode","wholeDocument"]},
                                "nodeId":{"type":"string","maxLength":64},
                                "startLine":{"type":"integer","minimum":1},
                                "endLine":{"type":"integer","minimum":1},
                                "paragraphIndex":{"type":"integer","minimum":0},
                                "occurrence":{"type":"integer","minimum":0},
                                "headingPath":{"type":"array","items":{"type":"string"}},
                                "previewText":{"type":"string","maxLength":200}
                            },
                            "required":["kind"],
                            "additionalProperties":false
                        }
                    },
                    "required":["artifactId","baseVersionId","content"],
                    "additionalProperties":false
                }),
                16 * 1024,
            ),
        };
        let write = matches!(self.kind, Kind::Create | Kind::Update | Kind::Patch);
        ToolDescriptor {
            name: name.into(),
            description: description.into(),
            input_schema: schema,
            permission: permission.into(),
            target: "Local artifacts in the current conversation".into(),
            outbound_fields: Vec::new(),
            result_destination: if write {
                "Saved locally; a short status is returned to the current model".into()
            } else {
                "Local content is returned to the current model only for this run".into()
            },
            timeout: Duration::from_secs(15),
            max_result_bytes,
        }
    }

    async fn execute_kind(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("artifact operation cancelled"));
        }
        let conn = self
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        if self.enforce_guide {
            self.check_guide(&conn, &context, &arguments)?;
        }
        match self.kind {
            Kind::Guide => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct GuideArgs {
                    r#type: ArtifactType,
                }
                let args: GuideArgs = parse_arguments(arguments)?;
                self.ledger.mark_read(&context.conversation_id, args.r#type);
                Ok(ToolOutput {
                    summary: format!("已阅读「{}」使用指南", type_label(args.r#type)),
                    content: guide_text(args.r#type),
                    side_effect_committed: false,
                    artifact_id: None,
                    artifact_version_id: None,
                    artifact_title: None,
                    artifact_type: None,
                    artifact_operation: Some("guide".into()),
                    compute_result: None,
                })
            }
            Kind::List => {
                let artifacts = repo::artifact::list(&conn, &context.conversation_id)?;
                let result = artifacts
                    .iter()
                    .map(|artifact| {
                        json!({
                            "id": artifact.id,
                            "type": artifact.r#type,
                            "title": artifact.title,
                            "currentVersionId": artifact.current_version_id,
                            "updatedAt": artifact.updated_at
                        })
                    })
                    .collect::<Vec<_>>();
                let content = serde_json::to_string(&result)?;
                Ok(ToolOutput {
                    summary: format!("已列出 {} 件作品", artifacts.len()),
                    content,
                    side_effect_committed: false,
                    artifact_id: None,
                    artifact_version_id: None,
                    artifact_title: None,
                    artifact_type: None,
                    artifact_operation: Some("list".into()),
                    compute_result: None,
                })
            }
            Kind::Read => {
                let args: ReadArgs = parse_arguments(arguments)?;
                if args.version_id.is_none() {
                    if let Ok(d) = drafts::ACTIVE.try_with(Clone::clone) {
                        if let Some((title, content, version, rev)) =
                            d.snapshot(&args.artifact_id)?
                        {
                            if args.path.is_some() || args.file_offset.is_some() {
                                return Err(AppError::invalid("path and fileOffset are only supported for imported webapps"));
                            }
                            let text = read_view(&args, &content, &version, rev)?;
                            if text.len() > MAX_READ_BYTES {
                                return Err(AppError::invalid("draft too large; request outline"));
                            }
                            return Ok(ToolOutput {
                                summary: format!("已读取「{title}」草稿"),
                                content: text,
                                side_effect_committed: false,
                                artifact_id: Some(args.artifact_id),
                                artifact_title: Some(title),
                                artifact_version_id: None,
                                artifact_type: Some(ArtifactType::Composition),
                                artifact_operation: Some("read".into()),
                                compute_result: None,
                            });
                        }
                    }
                }
                let document = repo::artifact::read(
                    &conn,
                    &self.data_dir,
                    &args.artifact_id,
                    args.version_id.as_deref(),
                )?;
                ensure_conversation(&document.conversation_id, &context.conversation_id)?;
                let mut document = document;
                if document.r#type == ArtifactType::WebApp {
                    document.content = webapp_read::read(
                        &self.data_dir, &document, args.path.as_deref(), args.file_offset,
                    )?;
                } else if args.path.is_some() || args.file_offset.is_some() {
                    return Err(AppError::invalid("path and fileOffset are only supported for imported webapps"));
                } else if document.r#type == ArtifactType::Composition {
                    document.content =
                        read_view(&args, &document.content, &document.version_id, 0)?;
                }
                if document.content.len() > MAX_READ_BYTES {
                    return Err(AppError::invalid(
                        "artifact is larger than the tool's 512 KiB read limit; use the source panel",
                    ));
                }
                Ok(ToolOutput {
                    summary: format!(
                        "已读取 {} 作品「{}」",
                        type_label(document.r#type),
                        document.title
                    ),
                    content: document.content,
                    side_effect_committed: false,
                    artifact_id: Some(document.id),
                    artifact_version_id: Some(document.version_id),
                    artifact_title: Some(document.title),
                    artifact_type: Some(document.r#type),
                    artifact_operation: Some("read".into()),
                    compute_result: None,
                })
            }
            Kind::Create => {
                let mut args: CreateArgs = parse_arguments(arguments.clone())?;
                if args.r#type == ArtifactType::Composition {
                    let mut spec: Value = serde_json::from_str(&args.content).map_err(|e| {
                        AppError::invalid(format!(
                            "invalid JSON in content at line {}, column {}",
                            e.line(),
                            e.column()
                        ))
                    })?;
                    if let Some(pool) = spec.get_mut("components").and_then(Value::as_object_mut) {
                        for c in pool.values_mut() {
                            resolve_excerpt(&conn, &context.conversation_id, c)?;
                        }
                    }
                    args.content = crate::artifact_spec::composer::normalize(&spec.to_string())?;
                }
                let call_hash = input_hash(&arguments)?;
                if args.r#type == ArtifactType::Composition
                    && serde_json::from_str::<Value>(&args.content)?["schemaVersion"] == 2
                {
                    if let Ok(d) = drafts::ACTIVE.try_with(Clone::clone) {
                        return d.stage(
                            self.db.clone(),
                            self.data_dir.clone(),
                            context,
                            None,
                            args.title,
                            args.content,
                            args.change_summary,
                        );
                    }
                }
                let document = repo::artifact::create_with_summary(
                    &conn,
                    &self.data_dir,
                    &context.conversation_id,
                    args.r#type,
                    &args.title,
                    &args.content,
                    args.language.as_deref(),
                    "agent",
                    args.change_summary.as_deref(),
                    Some(&context.assistant_message_id),
                    Some(&context.request_id),
                    Some(&context.call_id),
                    Some(&call_hash),
                )?;
                let _ = crate::local_search::index::upsert_artifact(
                    &conn,
                    &self.data_dir,
                    &document.id,
                );
                Ok(write_output(
                    &document.id,
                    &document.version_id,
                    document.r#type,
                    &document.title,
                    document.change_summary.as_deref(),
                    "create",
                ))
            }
            Kind::Update | Kind::Patch => {
                let args: UpdateArgs = if matches!(self.kind, Kind::Patch) {
                    let mut input: PatchArgs = parse_arguments(arguments.clone())?;
                    for op in &mut input.operations {
                        if op["op"] == "put" {
                            resolve_excerpt(&conn, &context.conversation_id, op)?;
                        }
                    }
                    if let Ok(d) = drafts::ACTIVE.try_with(Clone::clone) {
                        if let Some(rev) = input.draft_revision {
                            d.check_revision(&input.artifact_id, rev)?;
                        }
                        if let Some(content) = d.read(&input.artifact_id)? {
                            let updated =
                                crate::artifact_spec::composer::patch(&content, &input.operations)?;
                            return d.stage(
                                self.db.clone(),
                                self.data_dir.clone(),
                                context,
                                Some((&input.artifact_id, &input.base_version_id)),
                                String::new(),
                                updated,
                                input.change_summary,
                            );
                        }
                    }
                    let base = repo::artifact::read(
                        &conn,
                        &self.data_dir,
                        &input.artifact_id,
                        Some(&input.base_version_id),
                    )?;
                    ensure_conversation(&base.conversation_id, &context.conversation_id)?;
                    if base.r#type != ArtifactType::Composition || cancel.is_cancelled() {
                        return Err(AppError::invalid("patch requires an active composition"));
                    }
                    let content =
                        crate::artifact_spec::composer::patch(&base.content, &input.operations)?;
                    if let Ok(d) = drafts::ACTIVE.try_with(Clone::clone) {
                        return d.stage(
                            self.db.clone(),
                            self.data_dir.clone(),
                            context,
                            Some((&input.artifact_id, &input.base_version_id)),
                            base.title,
                            content,
                            input.change_summary,
                        );
                    }
                    UpdateArgs {
                        artifact_id: input.artifact_id,
                        base_version_id: input.base_version_id,
                        content,
                        title: None,
                        change_summary: input.change_summary,
                        target: None,
                        apply: None,
                    }
                } else {
                    parse_arguments(arguments.clone())?
                };
                let call_hash = input_hash(&arguments)?;
                let current = repo::artifact::read(&conn, &self.data_dir, &args.artifact_id, None)?;
                ensure_conversation(&current.conversation_id, &context.conversation_id)?;
                if matches!(self.kind, Kind::Update)
                    && current.r#type == ArtifactType::Composition
                    && serde_json::from_str::<Value>(&current.content)?["schemaVersion"] == 2
                    && args.target.is_none()
                {
                    return Err(AppError::invalid(
                        "use artifact.patch to preserve composition components",
                    ));
                }
                if let Some(target) = args.target {
                    if args.apply == Some(true) {
                        // Direct targeted write: reuse the proposal-apply machinery so the
                        // fragment is spliced server-side and the base version is re-checked.
                        let spec = repo::artifact::target_to_patch_spec(&target)?;
                        let target_json = serde_json::to_string(&target)?;
                        let fragment_hash =
                            repo::artifact::locate_target(current.r#type, &current.content, &spec, None)?
                                .original_hash;
                        let document = repo::artifact::apply_targeted_patch_with_hook(
                            &conn,
                            &self.data_dir,
                            &context.conversation_id,
                            &args.artifact_id,
                            &args.base_version_id,
                            &spec,
                            &fragment_hash,
                            &args.content,
                            args.title.as_deref(),
                            "agent",
                            args.change_summary.as_deref(),
                            Some(&context.assistant_message_id),
                            Some(&context.request_id),
                            Some(&context.call_id),
                            Some(&call_hash),
                            |tx, _, _, to_version, _| {
                                tx.execute(
                                    "UPDATE artifact_versions SET edit_target_json = ?1 WHERE id = ?2",
                                    rusqlite::params![target_json, to_version],
                                )?;
                                Ok(())
                            },
                        )?
                        .0;
                        let _ = crate::local_search::index::upsert_artifact(
                            &conn,
                            &self.data_dir,
                            &document.id,
                        );
                        return Ok(write_output(
                            &document.id,
                            &document.version_id,
                            document.r#type,
                            &document.title,
                            document.change_summary.as_deref(),
                            "update",
                        ));
                    }
                    let proposal = repo::artifact::proposal_create(
                        &conn,
                        &self.data_dir,
                        &ArtifactEditProposalCreateInput {
                            conversation_id: context.conversation_id.clone(),
                            artifact_id: args.artifact_id,
                            base_version_id: args.base_version_id,
                            target,
                            proposed_fragment: args.content,
                            proposed_title: args.title,
                            change_summary: args.change_summary,
                            request_id: Some(context.request_id),
                            call_id: Some(context.call_id),
                        },
                    )?;
                    let summary =
                        format!("已生成局部修改提案（待确认）：{}", proposal.change_summary);
                    return Ok(ToolOutput {
                        content: serde_json::to_string(&json!({
                            "proposalId": proposal.id,
                            "artifactId": proposal.artifact_id,
                            "baseVersionId": proposal.base_version_id,
                            "originalHash": proposal.original_hash,
                            "status": proposal.status,
                            "summary": summary
                        }))
                        .unwrap_or_else(|_| "Proposal created".into()),
                        summary,
                        side_effect_committed: false,
                        artifact_id: Some(proposal.artifact_id),
                        artifact_version_id: Some(proposal.base_version_id),
                        artifact_title: Some(current.title),
                        artifact_type: Some(current.r#type),
                        artifact_operation: Some("propose".into()),
                        compute_result: None,
                    });
                }
                let document = repo::artifact::update_with_options(
                    &conn,
                    &self.data_dir,
                    &args.artifact_id,
                    &args.base_version_id,
                    &args.content,
                    args.title.as_deref(),
                    "agent",
                    args.change_summary.as_deref(),
                    None,
                    Some(&context.assistant_message_id),
                    Some(&context.request_id),
                    Some(&context.call_id),
                    Some(&call_hash),
                )?;
                let _ = crate::local_search::index::upsert_artifact(
                    &conn,
                    &self.data_dir,
                    &document.id,
                );
                Ok(write_output(
                    &document.id,
                    &document.version_id,
                    document.r#type,
                    &document.title,
                    document.change_summary.as_deref(),
                    "update",
                ))
            }
        }
    }
}

#[async_trait]
impl AgentTool for ArtifactTool {
    fn descriptor(&self) -> ToolDescriptor {
        self.descriptor_for()
    }

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        self.execute_kind(context, arguments, cancel).await
    }

    fn precheck(&self, context: &ToolContext, arguments: &Value) -> AppResult<()> {
        if !self.enforce_guide {
            return Ok(());
        }
        match self.db.lock() {
            Ok(conn) => self.check_guide(&conn, context, arguments),
            Err(_) => Ok(()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadArgs {
    view: Option<String>,
    component_id: Option<String>,
    path: Option<String>,
    file_offset: Option<usize>,
    artifact_id: String,
    version_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateArgs {
    r#type: ArtifactType,
    title: String,
    content: String,
    language: Option<String>,
    change_summary: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateArgs {
    artifact_id: String,
    base_version_id: String,
    content: String,
    title: Option<String>,
    change_summary: Option<String>,
    target: Option<ArtifactEditTarget>,
    apply: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PatchArgs {
    draft_revision: Option<u32>,
    artifact_id: String,
    base_version_id: String,
    operations: Vec<Value>,
    change_summary: Option<String>,
}

fn resolve_excerpt(conn: &Connection, conversation: &str, c: &mut Value) -> AppResult<()> {
    use crate::contract::{MessageRole, MessageStatus};
    if c["type"] != "ChatSnapshot" {
        return Ok(());
    }
    let Some(ids) = c["props"].get("messageIds") else {
        return Ok(());
    };
    let ids = ids
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= 100)
        .ok_or_else(|| AppError::invalid("invalid excerpt"))?;
    let mut rows = Vec::new();
    for id in ids {
        let msg = repo::message::get(
            conn,
            id.as_str()
                .ok_or_else(|| AppError::invalid("invalid message id"))?,
        )?;
        ensure_conversation(&msg.conversation_id, conversation)?;
        if msg.status != MessageStatus::Done
            || !matches!(msg.role, MessageRole::User | MessageRole::Assistant)
        {
            return Err(AppError::invalid(
                "only completed user and assistant messages may be quoted",
            ));
        }
        rows.push(json!({"role":msg.role,"text":msg.content}));
    }
    c["props"] = json!({"messages":rows});
    Ok(())
}

fn read_view(args: &ReadArgs, content: &str, version: &str, rev: u32) -> AppResult<String> {
    let raw = crate::artifact_spec::composer::visible(content)?;
    let mut tree: Value = serde_json::from_str(&raw)?;
    match args.view.as_deref() {
        Some("outline") => {
            if let Some(pool) = tree.get_mut("components").and_then(Value::as_object_mut) {
                for c in pool.values_mut() {
                    if let Some(m) = c.as_object_mut() {
                        m.remove("props");
                    }
                }
            }
            let all: Value = serde_json::from_str(content)?;
            let variants: Vec<_> = all["variants"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .collect();
            Ok(json!({"artifactId":args.artifact_id,"baseVersionId":version,"draftRevision":rev,"variantNames":variants,"outline":tree}).to_string())
        }
        Some("component") => Ok(tree["components"]
            .get(args.component_id.as_deref().unwrap_or(""))
            .ok_or_else(|| AppError::invalid("component missing"))?
            .to_string()),
        Some("full") => Ok(content.into()),
        _ => Ok(raw),
    }
}
fn parse_arguments<T: for<'de> Deserialize<'de>>(value: Value) -> AppResult<T> {
    serde_json::from_value(value)
        .map_err(|error| AppError::invalid(format!("arguments are invalid: {error}")))
}

fn ensure_conversation(
    artifact_conversation_id: &str,
    current_conversation_id: &str,
) -> AppResult<()> {
    if artifact_conversation_id == current_conversation_id {
        Ok(())
    } else {
        Err(AppError::invalid(
            "artifact belongs to another conversation",
        ))
    }
}

fn input_hash(arguments: &Value) -> AppResult<String> {
    let bytes = serde_json::to_vec(arguments)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn type_label(artifact_type: ArtifactType) -> &'static str {
    match artifact_type {
        ArtifactType::Markdown => "Markdown",
        ArtifactType::Code => "代码",
        ArtifactType::Html => "网页",
        ArtifactType::Svg => "SVG",
        ArtifactType::Chart => "图表",
        ArtifactType::Composition => "组合页面",
        ArtifactType::Image => "图片",
        ArtifactType::Sheet => "表格",
        ArtifactType::Slides => "演示文稿",
        ArtifactType::WebApp => "网页产物",
        ArtifactType::Custom(_) => "自定义作品",
    }
}

fn write_output(
    artifact_id: &str,
    version_id: &str,
    artifact_type: ArtifactType,
    title: &str,
    change_summary: Option<&str>,
    operation: &str,
) -> ToolOutput {
    let action_label = if operation == "create" {
        "已创建"
    } else {
        "已更新"
    };
    let default_summary = format!(
        "{action_label} {} 作品「{title}」",
        type_label(artifact_type)
    );
    let human_summary = change_summary
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("{action_label}「{title}」：{s}"))
        .unwrap_or(default_summary);
    ToolOutput {
        content: serde_json::to_string(&json!({
            "id": artifact_id,
            "versionId": version_id,
            "type": artifact_type,
            "title": title,
            "summary": human_summary
        }))
        .unwrap_or_else(|_| "Artifact saved".into()),
        summary: human_summary,
        side_effect_committed: true,
        artifact_id: Some(artifact_id.to_owned()),
        artifact_version_id: Some(version_id.to_owned()),
        artifact_title: Some(title.to_owned()),
        artifact_type: Some(artifact_type),
        artifact_operation: Some(operation.to_owned()),
        compute_result: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn artifact_v2_real_tools_commit_reopen_and_undo() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "live").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "composing",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let dir = std::env::temp_dir().join(repo::new_id());
        let registry = ToolRegistry::new();
        register(&registry, db.clone(), dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: conv.id,
            assistant_message_id: msg.id,
            request_id: repo::new_id(),
            call_id: repo::new_id(),
        };
        let drafts = drafts::Drafts::default();
        let token = CancellationToken::new();
        let tree = json!({"schemaVersion":2,"components":{"one":{"name":"Opening","type":"Markdown","props":{"content":"Visible"}},"two":{"name":"Alternate","type":"Html","props":{"content":"<b>secret</b>"}}},"layout":{"id":"p","type":"Page","children":[{"ref":"one"}]},"tray":["two"]});
        let call = |wire: &str, args: Value| {
            let tool = registry.resolve_wire_name(wire).unwrap();
            let c = ToolContext {
                call_id: repo::new_id(),
                ..ctx.clone()
            };
            let cancel = token.clone();
            drafts::ACTIVE.scope(drafts.clone(), async move {
                tool.execute(c, args, cancel).await.unwrap()
            })
        };
        let result = call(
            "mc_artifact_create",
            json!({"title":"Demo","type":"composition","content":tree.to_string()}),
        )
        .await;
        assert!(!result.side_effect_committed);
        let id = result.artifact_id.unwrap();
        let raw = drafts.read(&id).unwrap().unwrap();
        let v: Value = serde_json::from_str(&raw).unwrap();
        let first = &v["layout"]["children"][0]["ref"];
        call("mc_artifact_patch",json!({"artifactId":id,"baseVersionId":"draft","operations":[{"op":"put","id":"qa","type":"Chat","name":"Ask","props":{"title":"Ask"}},{"op":"place","id":"qa","beforeId":first}]})).await;
        let saved = drafts.commit(&token).unwrap().remove(0).result.unwrap().document;
        let outline = call(
            "mc_artifact_read",
            json!({"artifactId":saved.id,"view":"outline"}),
        )
        .await;
        assert!(!outline.content.contains("secret"));
        let outline: Value = serde_json::from_str(&outline.content).unwrap();
        assert_eq!(outline["baseVersionId"], saved.version_id);
        let chat = outline["outline"]["layout"]["children"][0]["ref"]
            .as_str()
            .unwrap();
        call("mc_artifact_patch",json!({"artifactId":saved.id,"baseVersionId":saved.version_id,"operations":[{"op":"move","id":first,"position":"first"}]})).await;
        let changed = drafts.commit(&token).unwrap().remove(0).result.unwrap().document;
        let conn = db.lock().unwrap();
        repo::component_chat::append(
            &conn,
            &saved.id,
            chat,
            "question",
            "answer",
            &changed.version_id,
        )
        .unwrap();
        assert_eq!(
            repo::component_chat::history_at(&conn, &saved.id, chat, Some(&saved.version_id))
                .unwrap(),
            json!([])
        );
        assert_eq!(
            repo::component_chat::history(&conn, &saved.id, chat).unwrap()[0]["answer"],
            "answer"
        );
        let reopened = repo::artifact::read(&conn, &dir, &saved.id, None).unwrap();
        assert_eq!(reopened.version_number, 2);
        assert!(reopened.content.contains("secret"));
        assert_eq!(
            serde_json::from_str::<Value>(&reopened.content).unwrap()["layout"]["children"][0]
                ["ref"],
            *first
        );
        let restored = repo::artifact::revert_with_hook(
            &conn,
            &dir,
            &ctx.conversation_id,
            &saved.id,
            &changed.version_id,
            &saved.version_id,
            |_, _, _, _, _| Ok(()),
        )
        .unwrap();
        assert_eq!(restored.content, saved.content);
        assert_eq!(restored.version_number, 3);
    }
    #[tokio::test]
    async fn targeted_update_with_apply_saves_a_version_and_wrapped_json_is_normalized() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "apply").unwrap();
        let msg = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "working", MessageStatus::Done, None).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let dir = std::env::temp_dir().join(repo::new_id());
        let registry = ToolRegistry::new();
        register(&registry, db.clone(), dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: conv.id.clone(),
            assistant_message_id: msg.id.clone(),
            request_id: repo::new_id(),
            call_id: repo::new_id(),
        };
        let drafts = drafts::Drafts::default();
        let token = CancellationToken::new();
        let try_call = |wire: &str, mut args: Value| {
            let tool = registry.resolve_wire_name(wire).unwrap();
            // The runtime normalizes arguments before validation; mirror that here.
            normalize_fields(&tool.descriptor.name, &mut args);
            let c = ToolContext { call_id: repo::new_id(), ..ctx.clone() };
            let cancel = token.clone();
            let drafts = drafts.clone();
            async move { drafts::ACTIVE.scope(drafts, tool.execute(c, args, cancel)).await }
        };
        let created = try_call("mc_artifact_create", json!({"title":"Notes","type":"markdown","content":"# Title\n\nFirst paragraph.\n\nThird line.\n"})).await.unwrap();
        let (id, v1) = (created.artifact_id.unwrap(), created.artifact_version_id.unwrap());
        let applied = try_call("mc_artifact_update", json!({"artifactId":id,"baseVersionId":v1,"changeSummary":"edit","target":{"kind":"markdownParagraph","startLine":3,"endLine":3},"apply":true,"content":"Second paragraph."})).await.unwrap();
        assert_eq!(applied.artifact_operation.as_deref(), Some("update"));
        assert!(applied.side_effect_committed);
        let v2 = applied.artifact_version_id.unwrap();
        let doc = repo::artifact::read(&db.lock().unwrap(), &dir, &id, Some(&v2)).unwrap();
        assert_eq!(doc.content, "# Title\n\nSecond paragraph.\n\nThird line.\n");
        assert_eq!(repo::artifact::history(&db.lock().unwrap(), &id).unwrap().len(), 2);
        // A stale base version is refused instead of silently overwriting the newer text.
        let stale = try_call("mc_artifact_update", json!({"artifactId":id,"baseVersionId":v1,"target":{"kind":"markdownParagraph","startLine":3,"endLine":3},"apply":true,"content":"Stale"})).await;
        assert!(stale.is_err());
        assert!(stale.unwrap_err().message.contains("changed since"));
        // Without apply the call keeps creating a proposal for the user to confirm.
        let proposal = try_call("mc_artifact_update", json!({"artifactId":id,"baseVersionId":v2,"target":{"kind":"markdownParagraph","startLine":3,"endLine":3},"content":"Proposal"})).await.unwrap();
        assert_eq!(proposal.artifact_operation.as_deref(), Some("propose"));
        // Fenced JSON content and string-encoded props are accepted and normalized.
        let tree = json!({"schemaVersion":2,"components":{"m":{"name":"M","type":"Markdown","props":{"content":"Hi"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"m"}]},"tray":[]});
        let staged = try_call("mc_artifact_create", json!({"title":"Wrapped","type":"composition","content":format!("```json\n{tree}\n```")})).await.unwrap();
        let key = staged.artifact_id.unwrap();
        try_call("mc_artifact_patch", json!({"artifactId":key,"baseVersionId":"draft","operations":[{"op":"put","id":"q","type":"Chat","name":"Q","props":"{\"title\":\"Ask\"}"},{"op":"place","id":"q","position":"Last"}]})).await.unwrap();
        let staged = drafts.read(&key).unwrap().unwrap();
        let v: Value = serde_json::from_str(&staged).unwrap();
        assert_eq!(v["layout"]["children"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifact_guide_examples_match_descriptors_and_composer() {
        let guide = include_str!("../../skills/artifact/composition.md");
        let registry = ToolRegistry::new();
        register(
            &registry,
            Arc::new(Mutex::new(repo::test_conn())),
            std::env::temp_dir(),
        )
        .unwrap();
        let create = registry.resolve_wire_name("mc_artifact_create").unwrap();
        let patch = registry.resolve_wire_name("mc_artifact_patch").unwrap();
        // Patch examples use the alias keys of the mixed report example; map them to the
        // UUIDs the normalized example carries so every documented op is executed for real.
        // Placeholders written as `<alias>` stand for the real ids a model gets from the outline.
        fn lookup<'a>(ids: &'a std::collections::BTreeMap<String, String>, alias: &str) -> Option<&'a String> {
            let key = alias.trim().trim_matches(['<', '>']).to_owned();
            ids.get(&key)
        }
        fn remap_aliases(value: &mut Value, ids: &std::collections::BTreeMap<String, String>) {
            match value {
                Value::Object(map) => {
                    for (k, v) in map.iter_mut() {
                        if matches!(k.as_str(), "id" | "beforeId" | "afterId" | "with" | "parentId" | "ref") {
                            if let Some(real) = v.as_str().and_then(|a| lookup(ids, a)) {
                                *v = json!(real);
                            }
                        } else {
                            remap_aliases(v, ids);
                        }
                    }
                }
                Value::Array(items) => {
                    for item in items.iter_mut() {
                        if let Some(real) = item.as_str().and_then(|a| lookup(ids, a)) {
                            *item = json!(real);
                        } else {
                            remap_aliases(item, ids);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut ids = std::collections::BTreeMap::new();
        let mut mixed_report = String::new();
        let mut creates = 0;
        let mut patches = 0;
        for block in guide.split("```json").skip(1) {
            let content = block.split("```").next().unwrap().trim();
            let parsed: Value = serde_json::from_str(content).unwrap();
            if parsed.get("operations").is_some() {
                let mut args = parsed;
                remap_aliases(&mut args, &ids);
                crate::tools::validate_arguments(&patch.descriptor.input_schema, &args).unwrap();
                let input: PatchArgs = parse_arguments(args).unwrap();
                crate::artifact_spec::composer::patch(&mixed_report, &input.operations).unwrap();
                patches += 1;
                continue;
            }
            let args = json!({"title":"example","type":"composition","content":content});
            crate::tools::validate_arguments(&create.descriptor.input_schema, &args).unwrap();
            let input: CreateArgs = parse_arguments(args).unwrap();
            let normalized = crate::artifact_spec::composer::normalize(&input.content).unwrap();
            if parsed["components"].get("chart").is_some() {
                mixed_report = normalized.clone();
                let doc: Value = serde_json::from_str(&normalized).unwrap();
                for (id, c) in doc["components"].as_object().unwrap() {
                    ids.insert(c["name"].as_str().unwrap().to_owned(), id.clone());
                }
            }
            let args = json!({"artifactId":"id","baseVersionId":"draft","draftRevision":1,"operations":[{"op":"put","id":"summary","type":"Markdown","name":"Summary","props":{"content":"Done"}},{"op":"place","id":"summary","position":"last"}]});
            crate::tools::validate_arguments(&patch.descriptor.input_schema, &args).unwrap();
            let input: PatchArgs = parse_arguments(args).unwrap();
            crate::artifact_spec::composer::patch(&normalized, &input.operations).unwrap();
            creates += 1;
        }
        assert!(creates >= 2 && patches >= 6, "creates={creates} patches={patches}");
    }

    #[test]
    fn normalize_strips_optional_nulls_but_keeps_required_nulls() {
        let registry = ToolRegistry::new();
        register(
            &registry,
            Arc::new(Mutex::new(repo::test_conn())),
            std::env::temp_dir(),
        )
        .unwrap();
        let update = registry.resolve_wire_name("mc_artifact_update").unwrap();
        let patch = registry.resolve_wire_name("mc_artifact_patch").unwrap();
        let create = registry.resolve_wire_name("mc_artifact_create").unwrap();

        // 1. update: null optional fields + null target optional fields are removed;
        //    validation passes and deserialization into UpdateArgs succeeds.
        let mut update_args = json!({
            "artifactId": "art-1",
            "baseVersionId": "ver-1",
            "content": "更简洁的正文",
            "title": null,
            "changeSummary": null,
            "target": {
                "kind": "markdownParagraph",
                "paragraphIndex": 1,
                "nodeId": null,
                "startLine": null,
                "endLine": null,
                "occurrence": null,
                "headingPath": [],
                "previewText": null
            }
        });
        normalize_fields("artifact.update", &mut update_args);
        let update_obj = update_args.as_object().unwrap();
        assert!(update_obj.get("title").is_none());
        assert!(update_obj.get("changeSummary").is_none());
        let target = update_obj["target"].as_object().unwrap();
        assert_eq!(target["kind"], "markdownParagraph");
        assert_eq!(target["paragraphIndex"], 1);
        assert_eq!(target["headingPath"], json!([]));
        for null_key in ["nodeId", "startLine", "endLine", "occurrence", "previewText"] {
            assert!(target.get(null_key).is_none(), "{null_key} should be stripped");
        }
        crate::tools::validate_arguments(&update.descriptor.input_schema, &update_args).unwrap();
        let parsed: UpdateArgs = serde_json::from_value(update_args).unwrap();
        assert_eq!(parsed.artifact_id, "art-1");
        assert!(parsed.title.is_none());
        assert!(parsed.change_summary.is_none());
        assert!(parsed.target.is_some());

        // 2. update: a required null (content) must NOT be stripped; validation still fails.
        let mut required_null = json!({
            "artifactId": "art-1",
            "baseVersionId": "ver-1",
            "content": null,
            "title": null
        });
        normalize_fields("artifact.update", &mut required_null);
        assert!(required_null["content"].is_null());
        assert!(crate::tools::validate_arguments(&update.descriptor.input_schema, &required_null).is_err());
        assert!(serde_json::from_value::<UpdateArgs>(required_null).is_err());

        // 3. patch: optional nulls are removed; required operations kept.
        let mut patch_args = json!({
            "artifactId": "art-1",
            "baseVersionId": "ver-1",
            "operations": [{"op": "shelve", "id": "qa"}],
            "draftRevision": null,
            "changeSummary": null
        });
        normalize_fields("artifact.patch", &mut patch_args);
        let patch_obj = patch_args.as_object().unwrap();
        assert!(patch_obj.get("draftRevision").is_none());
        assert!(patch_obj.get("changeSummary").is_none());
        crate::tools::validate_arguments(&patch.descriptor.input_schema, &patch_args).unwrap();
        let parsed_patch: PatchArgs = serde_json::from_value(patch_args).unwrap();
        assert_eq!(parsed_patch.operations.len(), 1);

        // 4. create: optional nulls are removed; required type/title/content kept.
        let mut create_args = json!({
            "type": "markdown",
            "title": "标题",
            "content": "正文",
            "language": null,
            "changeSummary": null
        });
        normalize_fields("artifact.create", &mut create_args);
        let create_obj = create_args.as_object().unwrap();
        assert!(create_obj.get("language").is_none());
        assert!(create_obj.get("changeSummary").is_none());
        crate::tools::validate_arguments(&create.descriptor.input_schema, &create_args).unwrap();
        let parsed_create: CreateArgs = serde_json::from_value(create_args).unwrap();
        assert_eq!(parsed_create.title, "标题");
    }

    #[test]
    fn chart_guide_json_examples_pass_chart_validation() {
        let mut checked = 0;
        for block in GUIDE_CHART.split("```json").skip(1) {
            let content = block.split("```").next().unwrap().trim();
            crate::artifact_spec::validate_chart_json(content).unwrap();
            checked += 1;
        }
        assert!(checked >= 1);
    }

    #[test]
    fn guides_are_complete_and_documented_limits_match_the_code() {
        for artifact_type in [
            ArtifactType::Markdown,
            ArtifactType::Code,
            ArtifactType::Html,
            ArtifactType::Svg,
            ArtifactType::Chart,
            ArtifactType::Composition,
        ] {
            let text = guide_text(artifact_type);
            let guide = type_guide(artifact_type);
            for section in ["**Template trap.**", "**Better choice.**", "**Check.**"] {
                assert!(guide.contains(section), "{} missing {section}", type_key(artifact_type));
            }
            let version = format!("(v{GUIDE_VERSION})");
            assert!(guide.lines().next().unwrap().contains(&version));
            assert!(GUIDE_COMMON.lines().next().unwrap().contains(&version));
            assert!(text.contains("Limits (hard)") || text.contains("Call boundaries"), "{}", type_key(artifact_type));
            assert!(text.contains("How to make it good") || text.contains("Quality principles"));
            assert!(text.len() < MAX_GUIDE_BYTES, "guide too large: {}", type_key(artifact_type));
        }
        // The numbers the guides promise must be the numbers the code enforces.
        let common = GUIDE_COMMON;
        assert!(common.contains("24,000 characters"));
        assert!(common.contains("64 KiB"));
        assert!(common.contains("1–200 per call"));
        assert!(GUIDE_COMPOSITION.contains("≤ 200"));
        assert!(GUIDE_COMPOSITION.contains("≤ 12"));
        assert!(GUIDE_COMPOSITION.contains("≤ 20,000"));
        assert!(GUIDE_CHART.contains("1–500 items"));
        assert_eq!(crate::artifact_spec::MAX_NODES, 200);
        assert_eq!(crate::artifact_spec::MAX_DEPTH, 8);
        assert_eq!(crate::artifact_spec::MAX_CHARTS, 12);
        assert_eq!(crate::artifact_spec::MAX_TOTAL_POINTS, 20_000);
        assert_eq!(crate::artifact_spec::MAX_CATEGORIES, 500);
        assert_eq!(crate::artifact_spec::MAX_SERIES, 20);
        assert_eq!(crate::artifact_spec::MAX_TABLE_ROWS, 500);
        assert_eq!(crate::artifact_spec::MAX_TABLE_COLS, 50);
        assert_eq!(crate::artifact_spec::MAX_LIST_ITEMS, 100);
        assert_eq!(crate::artifact_spec::MAX_SVG_BYTES, 512 * 1024);
        // Descriptor limits quoted in the common guide.
        let registry = ToolRegistry::new();
        register(&registry, Arc::new(Mutex::new(repo::test_conn())), std::env::temp_dir()).unwrap();
        let create = registry.resolve_wire_name("mc_artifact_create").unwrap();
        assert_eq!(create.descriptor.input_schema["properties"]["content"]["maxLength"], 24000);
        assert_eq!(create.descriptor.input_schema["properties"]["title"]["maxLength"], 256);
        assert_eq!(create.descriptor.input_schema["properties"]["changeSummary"]["maxLength"], 200);
        let patch = registry.resolve_wire_name("mc_artifact_patch").unwrap();
        assert_eq!(patch.descriptor.input_schema["properties"]["operations"]["maxItems"], 200);
    }

    fn gate_fixture() -> (ToolRegistry, Arc<Mutex<Connection>>, String, String) {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "gate").unwrap();
        let msg = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "work", MessageStatus::Done, None).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        register_guarded(&registry, db.clone(), std::env::temp_dir().join(repo::new_id())).unwrap();
        (registry, db, conv.id, msg.id)
    }

    async fn gate_call(
        registry: &ToolRegistry,
        conversation_id: &str,
        message_id: &str,
        request_id: &str,
        wire: &str,
        args: Value,
    ) -> AppResult<ToolOutput> {
        let tool = registry.resolve_wire_name(wire).unwrap();
        let context = ToolContext {
            conversation_id: conversation_id.to_owned(),
            assistant_message_id: message_id.to_owned(),
            request_id: request_id.to_owned(),
            call_id: repo::new_id(),
        };
        tool.execute(context, args, CancellationToken::new()).await
    }

    fn markdown_create() -> Value {
        json!({"type":"markdown","title":"Notes","content":"# Title\n\nBody."})
    }

    #[tokio::test]
    async fn writes_are_blocked_until_the_type_guide_is_read() {
        let (registry, _db, conv, msg) = gate_fixture();
        let err = gate_call(&registry, &conv, &msg, "r1", "mc_artifact_create", markdown_create())
            .await
            .err()
            .expect("unread guide must block the write");
        assert!(is_guide_required(&err));
        assert!(err.message.contains("artifact.guide") && err.message.contains("markdown"));
        let (label, hint) = feedback(&err);
        assert!(label.contains("指南") && hint.contains("artifact.guide"));

        // Reading another type's guide does not unlock this type.
        gate_call(&registry, &conv, &msg, "r1", "mc_artifact_guide", json!({"type":"chart"}))
            .await
            .unwrap();
        assert!(gate_call(&registry, &conv, &msg, "r2", "mc_artifact_create", markdown_create())
            .await
            .is_err());

        let guide = gate_call(&registry, &conv, &msg, "r3", "mc_artifact_guide", json!({"type":"markdown"}))
            .await
            .unwrap();
        assert!(guide.content.contains("Artifact guide: markdown") && guide.content.contains("common rules"));
        assert!(!guide.side_effect_committed);
        let created = gate_call(&registry, &conv, &msg, "r4", "mc_artifact_create", markdown_create())
            .await
            .unwrap();
        assert_eq!(created.artifact_operation.as_deref(), Some("create"));
    }

    #[tokio::test]
    async fn update_and_patch_are_gated_by_the_stored_artifact_type() {
        let (registry, db, conv, msg) = gate_fixture();
        gate_call(&registry, &conv, &msg, "a", "mc_artifact_guide", json!({"type":"markdown"}))
            .await
            .unwrap();
        let created = gate_call(&registry, &conv, &msg, "a", "mc_artifact_create", markdown_create())
            .await
            .unwrap();
        let id = created.artifact_id.clone().unwrap();
        let version = created.artifact_version_id.clone().unwrap();

        // A different conversation has not read the guide yet.
        let other = {
            let conn = db.lock().unwrap();
            repo::conversation::create(&conn, "other").unwrap().id
        };
        let update = json!({"artifactId":id,"baseVersionId":version,"content":"# Title\n\nChanged."});
        let err = gate_call(&registry, &other, &msg, "b", "mc_artifact_update", update.clone())
            .await
            .err()
            .unwrap();
        assert!(is_guide_required(&err), "{}", err.message);

        // The same conversation already read it.
        let ok = gate_call(&registry, &conv, &msg, "c", "mc_artifact_update", update).await;
        assert!(ok.is_ok(), "{:?}", ok.err().map(|e| e.message));

        // Patch needs the composition guide, not the markdown one.
        let patch = json!({"artifactId":id,"baseVersionId":"draft","operations":[{"op":"setTheme","theme":{"mode":"dark"}}]});
        let err = gate_call(&registry, &conv, &msg, "d", "mc_artifact_patch", patch)
            .await
            .err()
            .unwrap();
        assert!(is_guide_required(&err) && err.message.contains("composition"));

        // Reads never need the guide.
        gate_call(&registry, &other, &msg, "e", "mc_artifact_list", json!({})).await.unwrap();
    }

    #[tokio::test]
    async fn the_gate_releases_after_two_blocks_in_one_request() {
        let (registry, _db, conv, msg) = gate_fixture();
        for _ in 0..GUIDE_BLOCKS_PER_REQUEST {
            let err = gate_call(&registry, &conv, &msg, "loop", "mc_artifact_create", markdown_create())
                .await
                .err()
                .unwrap();
            assert!(is_guide_required(&err));
        }
        // Third unread attempt in the same request is let through; a new request is gated again.
        gate_call(&registry, &conv, &msg, "loop", "mc_artifact_create", markdown_create())
            .await
            .unwrap();
        let err = gate_call(&registry, &conv, &msg, "fresh", "mc_artifact_create", markdown_create())
            .await
            .err()
            .unwrap();
        assert!(is_guide_required(&err));
    }

    #[test]
    fn an_outdated_guide_version_does_not_count_as_read() {
        let ledger = GuideLedger::default();
        ledger.mark_read_version("c", ArtifactType::Chart, GUIDE_VERSION - 1);
        assert!(ledger.check("c", "req-old", ArtifactType::Chart, "artifact.create").is_err());
        ledger.mark_read("c", ArtifactType::Chart);
        assert!(ledger.check("c", "req-new", ArtifactType::Chart, "artifact.create").is_ok());
        // State is per conversation.
        assert!(ledger.check("d", "req-d", ArtifactType::Chart, "artifact.create").is_err());
    }

    #[test]
    fn guide_tool_is_added_only_with_a_writing_tool() {
        let (registry, _db, _conv, _msg) = gate_fixture();
        let none = with_guide_tool(&registry, vec!["artifact.read".into(), "artifact.list".into()]);
        assert!(!none.iter().any(|t| t == "artifact.guide"));
        let with = with_guide_tool(&registry, vec!["artifact.update".into()]);
        assert_eq!(with, vec!["artifact.update".to_owned(), "artifact.guide".to_owned()]);
        assert_eq!(with_guide_tool(&registry, with.clone()), with);
        let empty = ToolRegistry::new();
        assert_eq!(
            with_guide_tool(&empty, vec!["artifact.update".into()]),
            vec!["artifact.update".to_owned()]
        );
    }

    #[test]
    fn production_registry_registers_only_scoped_artifact_tools() {
        let conn = crate::repo::test_conn();
        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        let root =
            std::env::temp_dir().join(format!("musecanvas-tool-artifacts-{}", repo::new_id()));
        register(&registry, db, root).unwrap();
        let tools = registry.list().unwrap();
        assert_eq!(
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "artifact.create",
                "artifact.guide",
                "artifact.list",
                "artifact.patch",
                "artifact.read",
                "artifact.update"
            ]
        );
        assert!(tools
            .iter()
            .all(|tool| tool.target == "Local artifacts in the current conversation"));
    }

    async fn run_tool(
        registry: &ToolRegistry,
        ctx: &ToolContext,
        wire: &str,
        args: Value,
    ) -> AppResult<ToolOutput> {
        let tool = registry.resolve_wire_name(wire).unwrap();
        tool.execute(
            ToolContext {
                call_id: repo::new_id(),
                ..ctx.clone()
            },
            args,
            CancellationToken::new(),
        )
        .await
    }

    #[test]
    fn strip_json_wrapper_handles_fences_prose_and_malformed_edges() {
        assert_eq!(strip_json_wrapper("{\"a\":1}"), None);
        assert_eq!(strip_json_wrapper("[1,2]"), None);
        assert_eq!(strip_json_wrapper("```json\n```"), None);
        assert_eq!(strip_json_wrapper("```json"), None);
        assert_eq!(
            strip_json_wrapper("```json\n{\"a\":1}\n```"),
            Some("{\"a\":1}\n".to_owned())
        );
        assert_eq!(
            strip_json_wrapper("Here is the JSON:\n{\"a\":1}\nDone."),
            Some("{\"a\":1}".to_owned())
        );
        assert_eq!(strip_json_wrapper("prefix {\"a\":1"), None);
        assert_eq!(strip_json_wrapper("}{"), None);
        assert_eq!(strip_json_wrapper("no json here"), None);
    }

    #[test]
    fn normalize_fields_covers_non_objects_coercion_and_missing_collections() {
        let mut non_object = json!([1, 2]);
        normalize_fields("artifact.create", &mut non_object);
        assert_eq!(non_object, json!([1, 2]));

        let mut unknown = json!({"value": 1});
        normalize_fields("other.tool", &mut unknown);
        assert_eq!(unknown, json!({"value": 1}));

        let mut object_create =
            json!({"type":"composition","title":"T","content":{"schemaVersion":2}});
        normalize_fields("artifact.create", &mut object_create);
        assert!(object_create["content"].is_string());
        let parsed: Value =
            serde_json::from_str(object_create["content"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["schemaVersion"], 2);

        let mut chart = json!({
            "type":"chart",
            "title":"C",
            "content":"```json\n{\"type\":\"bar\"}\n```"
        });
        normalize_fields("artifact.create", &mut chart);
        assert_eq!(chart["content"], "{\"type\":\"bar\"}\n");

        let mut non_string = json!({"type":"composition","title":"T","content":42});
        normalize_fields("artifact.create", &mut non_string);
        assert_eq!(non_string["content"], 42);

        let mut missing_content = json!({"type":"composition","title":"T"});
        normalize_fields("artifact.create", &mut missing_content);
        assert!(missing_content.get("content").is_none());

        let mut update = json!({"content":"```json\nnew\n```"});
        normalize_fields("artifact.update", &mut update);
        assert_eq!(update["content"], "new\n");

        let mut update_edge = json!({"content":"```json\n```"});
        normalize_fields("artifact.update", &mut update_edge);
        assert_eq!(update_edge["content"], "```json\n```");

        let mut patch = json!({"operations":[
            {"op":"put","props":"{\"title\":\"Ask\"}","position":"FIRST"},
            {"op":"shelve","props":"not-json","position":5},
            "ignored"
        ]});
        normalize_fields("artifact.patch", &mut patch);
        assert_eq!(patch["operations"][0]["props"], json!({"title":"Ask"}));
        assert_eq!(patch["operations"][0]["position"], "first");
        assert_eq!(patch["operations"][1]["props"], "not-json");
        assert_eq!(patch["operations"][1]["position"], 5);

        let mut patch_bad = json!({"operations": {"not": "array"}});
        normalize_fields("artifact.patch", &mut patch_bad);
        assert!(patch_bad["operations"].is_object());
    }

    #[test]
    fn classify_feedback_labels_and_contract_helpers_cover_every_branch() {
        let cases = vec![
            (AppError::invalid("guide required"), "guide_required"),
            (AppError::invalid("网页产物只能通过已确认的目录导入创建，不能提交任意文件清单"), "imported_output_read_only"),
            (AppError::invalid("网页产物文件只读，请通过重新导入创建新版本"), "imported_output_read_only"),
            (AppError::invalid("size exceeds 64 KiB"), "too_large"),
            (AppError::invalid("size exceeds 2 MiB"), "too_large"),
            (AppError::invalid("identical rejected input"), "repeated"),
            (AppError::invalid("artifact changed since read"), "stale"),
            (AppError::invalid("草稿已更新"), "stale"),
            (AppError::invalid("hash mismatch"), "stale"),
            (AppError::invalid("作品已变化"), "stale"),
            (AppError::invalid("use artifact.patch"), "wrong_tool"),
            (AppError::invalid("draft base mismatch"), "draft_base"),
            (AppError::invalid("draft too large"), "read_too_large"),
            (AppError::invalid("exceeds 512 KiB"), "read_too_large"),
            (AppError::invalid("use the source panel"), "read_too_large"),
            (AppError::invalid("patch requires an active composition"), "not_composition"),
            (AppError::invalid("component missing"), "component_missing"),
            (AppError::invalid("belongs to another conversation"), "other_conversation"),
            (AppError::invalid("may be quoted"), "excerpt"),
            (AppError::invalid("invalid excerpt"), "excerpt"),
            (AppError::invalid("invalid message id"), "excerpt"),
            (AppError::invalid("invalid JSON"), "json"),
            (AppError::not_found("record not found"), "not_found"),
            (AppError::invalid("delta"), "invalid_chart"),
            (AppError::invalid("series"), "invalid_chart"),
            (AppError::invalid("columns"), "invalid_chart"),
            (AppError::invalid("rows"), "invalid_chart"),
            (AppError::invalid("chart"), "invalid_chart"),
            (AppError::invalid("layout"), "invalid_layout"),
            (AppError::invalid("composition"), "invalid_layout"),
            (AppError::invalid("unexpected failure"), "invalid_arguments"),
        ];
        for (error, code) in cases {
            let failure = classify(&error);
            assert_eq!(failure.code, code, "{}", error.message);
            assert!(!failure.user.is_empty());
            assert!(!failure.next.is_empty());
            let (label, hint) = feedback(&error);
            assert_eq!(label, failure.user);
            if code == "guide_required" {
                assert!(hint.contains("artifact.guide"));
            } else {
                assert!(hint.contains(code));
            }
        }
        let (_, hint) = feedback(&AppError::invalid(
            "guide required: call artifact.guide with type \"chart\"",
        ));
        assert!(hint.contains("type \"chart\""));
        let (_, hint) = feedback(&AppError::invalid("guide required"));
        assert!(hint.contains("the work's type"));

        for (artifact_type, key, label) in [
            (ArtifactType::Markdown, "markdown", "Markdown"),
            (ArtifactType::Code, "code", "代码"),
            (ArtifactType::Html, "html", "网页"),
            (ArtifactType::Svg, "svg", "SVG"),
            (ArtifactType::Chart, "chart", "图表"),
            (ArtifactType::Composition, "composition", "组合页面"),
        ] {
            assert_eq!(type_key(artifact_type), key);
            assert_eq!(type_label(artifact_type), label);
        }

        ensure_conversation("same", "same").unwrap();
        assert!(ensure_conversation("a", "b")
            .unwrap_err()
            .message
            .contains("belongs to another conversation"));

        let err = parse_arguments::<ReadArgs>(json!({})).err().unwrap();
        assert!(err.message.contains("arguments are invalid"));
        let parsed: ReadArgs = parse_arguments(json!({"artifactId":"a"})).unwrap();
        assert_eq!(parsed.artifact_id, "a");
    }

    #[test]
    fn read_view_supports_outline_component_full_and_default_views() {
        let content = json!({
            "components": {
                "obj": {"name":"N","type":"Markdown","props":{"content":"secret"}},
                "raw": 7
            },
            "variants": {"alt": {"theme": {}}}
        })
        .to_string();
        let args = |view: Option<&str>, component: Option<&str>| ReadArgs {
            view: view.map(str::to_owned),
            component_id: component.map(str::to_owned),
            path: None,
            file_offset: None,
            artifact_id: "art".into(),
            version_id: None,
        };

        let outline = read_view(&args(Some("outline"), None), &content, "v1", 3).unwrap();
        let outline_value: Value = serde_json::from_str(&outline).unwrap();
        assert_eq!(outline_value["draftRevision"], 3);
        assert_eq!(outline_value["variantNames"], json!(["alt"]));
        assert!(outline_value["outline"]["components"]["obj"]
            .get("props")
            .is_none());
        assert_eq!(outline_value["outline"]["components"]["raw"], 7);

        let component = read_view(&args(Some("component"), Some("obj")), &content, "v1", 0)
            .unwrap();
        let component_value: Value = serde_json::from_str(&component).unwrap();
        assert_eq!(component_value["name"], "N");
        assert!(read_view(&args(Some("component"), Some("missing")), &content, "v1", 0)
            .unwrap_err()
            .message
            .contains("component missing"));
        assert!(read_view(&args(Some("component"), None), &content, "v1", 0)
            .unwrap_err()
            .message
            .contains("component missing"));

        assert_eq!(
            read_view(&args(Some("full"), None), &content, "v1", 0).unwrap(),
            content
        );
        assert_eq!(
            read_view(&args(None, None), &content, "v1", 0).unwrap(),
            content
        );
        assert_eq!(
            read_view(&args(Some("other"), None), &content, "v1", 0).unwrap(),
            content
        );
    }

    #[test]
    fn resolve_excerpt_validates_citation_ranges_roles_and_conversation() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "excerpt").unwrap();
        let other = repo::conversation::create(&conn, "other").unwrap();
        let user = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "hello",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let assistant = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "world",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let system = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::System,
            "sys",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let streaming = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "partial",
            MessageStatus::Streaming,
            None,
        )
        .unwrap();
        let foreign = repo::message::insert(
            &conn,
            &other.id,
            MessageRole::User,
            "secret",
            MessageStatus::Done,
            None,
        )
        .unwrap();

        let mut other_type = json!({"type":"Text","props":{"messageIds":[]}});
        resolve_excerpt(&conn, &conv.id, &mut other_type).unwrap();
        assert_eq!(other_type["props"]["messageIds"], json!([]));

        let mut no_ids = json!({"type":"ChatSnapshot","props":{}});
        resolve_excerpt(&conn, &conv.id, &mut no_ids).unwrap();
        assert!(no_ids["props"].get("messageIds").is_none());

        for bad in [
            json!({"type":"ChatSnapshot","props":{"messageIds":"bad"}}),
            json!({"type":"ChatSnapshot","props":{"messageIds":[]}}),
            json!({"type":"ChatSnapshot","props":{"messageIds": vec!["x"; 101]}}),
        ] {
            let mut value = bad;
            assert!(resolve_excerpt(&conn, &conv.id, &mut value)
                .unwrap_err()
                .message
                .contains("invalid excerpt"));
        }

        let mut bad_id = json!({"type":"ChatSnapshot","props":{"messageIds":[42]}});
        assert!(resolve_excerpt(&conn, &conv.id, &mut bad_id)
            .unwrap_err()
            .message
            .contains("invalid message id"));

        let mut missing_msg = json!({"type":"ChatSnapshot","props":{"messageIds":["missing-id"]}});
        assert!(resolve_excerpt(&conn, &conv.id, &mut missing_msg).is_err());

        let mut foreign_ids =
            json!({"type":"ChatSnapshot","props":{"messageIds":[foreign.id.clone()]}});
        assert!(resolve_excerpt(&conn, &conv.id, &mut foreign_ids)
            .unwrap_err()
            .message
            .contains("belongs to another conversation"));

        let mut system_ids =
            json!({"type":"ChatSnapshot","props":{"messageIds":[system.id.clone()]}});
        assert!(resolve_excerpt(&conn, &conv.id, &mut system_ids)
            .unwrap_err()
            .message
            .contains("may be quoted"));

        let mut streaming_ids =
            json!({"type":"ChatSnapshot","props":{"messageIds":[streaming.id.clone()]}});
        assert!(resolve_excerpt(&conn, &conv.id, &mut streaming_ids)
            .unwrap_err()
            .message
            .contains("may be quoted"));

        let mut valid =
            json!({"type":"ChatSnapshot","props":{"messageIds":[user.id.clone(), assistant.id.clone()]}});
        resolve_excerpt(&conn, &conv.id, &mut valid).unwrap();
        assert_eq!(
            valid["props"],
            json!({"messages":[
                {"role":"user","text":"hello"},
                {"role":"assistant","text":"world"}
            ]})
        );
    }

    #[test]
    fn guide_ledger_handles_poisoned_state_and_block_map_cleanup() {
        let ledger = GuideLedger::default();
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ledger.state.lock().unwrap();
            panic!("poison ledger state");
        }));
        assert!(poisoned.is_err());
        ledger.mark_read("conv", ArtifactType::Markdown);
        assert!(ledger
            .check("conv", "req", ArtifactType::Markdown, "artifact.create")
            .is_ok());

        let ledger = GuideLedger::default();
        for index in 0..258 {
            let request_id = format!("loop-{index}");
            assert!(ledger
                .check("conv", &request_id, ArtifactType::Code, "artifact.create")
                .is_err());
        }
        assert_eq!(ledger.state.lock().unwrap().blocked.len(), 1);
    }

    #[tokio::test]
    async fn cancelled_poisoned_invalid_and_guarded_calls_cover_error_paths() {
        let dir = std::env::temp_dir().join(format!("musecanvas-art-errors-{}", repo::new_id()));
        let db = Arc::new(Mutex::new(repo::test_conn()));
        let registry = ToolRegistry::new();
        register(&registry, db.clone(), dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: "conv".into(),
            assistant_message_id: "msg".into(),
            request_id: "req".into(),
            call_id: "call".into(),
        };
        let list = registry.resolve_wire_name("mc_artifact_list").unwrap();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let err = list
            .execute(ctx.clone(), json!({}), cancelled)
            .await
            .unwrap_err();
        assert!(err.message.contains("artifact operation cancelled"));

        let guide = registry.resolve_wire_name("mc_artifact_guide").unwrap();
        let err = guide
            .execute(ctx.clone(), json!({"type": 5}), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(err.message.contains("arguments are invalid"));

        let poison = db.clone();
        assert!(std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison artifact database mutex");
        })
        .join()
        .is_err());
        let err = list
            .execute(ctx.clone(), json!({}), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(err.message.contains("database lock poisoned"));

        let guarded = ToolRegistry::new();
        register_guarded(&guarded, db, dir.clone()).unwrap();
        let create = guarded.resolve_wire_name("mc_artifact_create").unwrap();
        create.precheck(&ctx, &markdown_create()).unwrap();

        let guarded_fresh = ToolRegistry::new();
        register_guarded(&guarded_fresh, Arc::new(Mutex::new(repo::test_conn())), dir).unwrap();
        let update = guarded_fresh.resolve_wire_name("mc_artifact_update").unwrap();
        let err = update
            .execute(
                ctx,
                json!({"artifactId":"missing","baseVersionId":"ver","content":"text"}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn webapp_tool_reads_are_bounded_explicit_and_conversation_scoped() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "website reads").unwrap();
        let other = repo::conversation::create(&conn, "other").unwrap();
        let msg = repo::message::insert(
            &conn, &conv.id, MessageRole::Assistant, "reading", MessageStatus::Done, None,
        ).unwrap();
        let dir = std::env::temp_dir().join(format!("musecanvas-webapp-tools-{}", repo::new_id()));
        let source = dir.join("source");
        std::fs::create_dir_all(source.join("assets")).unwrap();
        std::fs::write(source.join("index.html"), "<h1>Imported, not source</h1>").unwrap();
        std::fs::write(source.join("assets/picture.png"), [0, 255, 1, 128]).unwrap();
        std::fs::write(source.join("assets/long.txt"), "汉".repeat(30_000)).unwrap();
        for n in 0..105 {
            std::fs::write(source.join(format!("assets/file-{n:03}.js")), "explicit file content").unwrap();
        }
        let prepared = crate::webapp::scan_directory(&source).unwrap();
        crate::webapp::persist_prepared(&dir, &prepared).unwrap();
        let doc = repo::artifact::create_imported_webapp(
            &conn, &dir, &conv.id, "Website", &prepared.manifest.to_content().unwrap(),
        ).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        register(&registry, db, dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: conv.id, assistant_message_id: msg.id,
            request_id: repo::new_id(), call_id: repo::new_id(),
        };
        let read = |args| run_tool(&registry, &ctx, "mc_artifact_read", args);
        let first = read(json!({"artifactId": doc.id})).await.unwrap();
        let first: Value = serde_json::from_str(&first.content).unwrap();
        assert_eq!(first["payloadKind"], "importedDist");
        assert_eq!(first["readOnly"], true);
        assert_eq!(first["versionId"], doc.version_id);
        assert_eq!(first["fileCount"], 108);
        assert_eq!(first["files"].as_array().unwrap().len(), 100);
        assert_eq!(first["nextFileOffset"], 100);
        assert!(!first.to_string().contains("explicit file content"));
        assert!(!first.to_string().contains(&source.to_string_lossy().to_string()));

        let second = read(json!({"artifactId": doc.id, "fileOffset": 100})).await.unwrap();
        let second: Value = serde_json::from_str(&second.content).unwrap();
        assert_eq!(second["files"].as_array().unwrap().len(), 8);
        assert!(second["nextFileOffset"].is_null());

        let text = read(json!({"artifactId": doc.id, "path":"assets/file-000.js"})).await.unwrap();
        let text: Value = serde_json::from_str(&text.content).unwrap();
        assert_eq!(text["file"]["text"], "explicit file content");
        assert_eq!(text["file"]["truncated"], false);
        let binary = read(json!({"artifactId": doc.id, "path":"assets/picture.png"})).await.unwrap();
        let binary: Value = serde_json::from_str(&binary.content).unwrap();
        assert!(binary["file"]["text"].is_null());
        assert_eq!(binary["file"]["sizeBytes"], 4);
        let long = read(json!({"artifactId": doc.id, "path":"assets/long.txt"})).await.unwrap();
        let long: Value = serde_json::from_str(&long.content).unwrap();
        let excerpt = long["file"]["text"].as_str().unwrap();
        assert!(excerpt.len() <= 64 * 1024);
        assert!(excerpt.len() > 60 * 1024);
        assert_eq!(long["file"]["truncated"], true);
        assert!(!excerpt.contains('\u{fffd}'));

        assert!(read(json!({"artifactId": doc.id, "path":"../source/index.html"})).await.is_err());
        assert!(read(json!({"artifactId": doc.id, "path":"missing.js"})).await.is_err());
        assert!(read(json!({"artifactId": doc.id, "path":"index.html", "fileOffset":1})).await.is_err());
        let rejected = run_tool(&registry, &ctx, "mc_artifact_update", json!({
            "artifactId":doc.id,"baseVersionId":doc.version_id,"content":"{}"
        })).await.unwrap_err();
        assert_eq!(classify(&rejected).code, "imported_output_read_only");
        let unchanged = read(json!({"artifactId":doc.id})).await.unwrap();
        assert_eq!(unchanged.artifact_version_id.as_deref(), Some(doc.version_id.as_str()));
        let foreign = ToolContext { conversation_id: other.id, ..ctx.clone() };
        assert!(run_tool(&registry, &foreign, "mc_artifact_read", json!({"artifactId":doc.id,"path":"index.html"})).await.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn tool_list_persisted_reads_composition_fallback_and_limits() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "reads").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "work",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let conv_id = conv.id.clone();
        let msg_id = msg.id.clone();
        let db = Arc::new(Mutex::new(conn));
        let dir = std::env::temp_dir().join(format!("musecanvas-art-reads-{}", repo::new_id()));
        let registry = ToolRegistry::new();
        register(&registry, db.clone(), dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: conv_id.clone(),
            assistant_message_id: msg_id,
            request_id: repo::new_id(),
            call_id: repo::new_id(),
        };

        let created = run_tool(
            &registry,
            &ctx,
            "mc_artifact_create",
            json!({"title":"Notes","type":"markdown","content":"# Notes\n\nBody"}),
        )
        .await
        .unwrap();
        let markdown_id = created.artifact_id.clone().unwrap();
        let markdown_version = created.artifact_version_id.clone().unwrap();

        let listed = run_tool(&registry, &ctx, "mc_artifact_list", json!({}))
            .await
            .unwrap();
        let listed_value: Value = serde_json::from_str(&listed.content).unwrap();
        assert_eq!(listed_value.as_array().unwrap().len(), 1);
        assert_eq!(listed_value[0]["id"], markdown_id);
        assert_eq!(listed_value[0]["type"], "markdown");
        assert_eq!(listed_value[0]["title"], "Notes");
        assert_eq!(listed_value[0]["currentVersionId"], markdown_version);
        assert!(listed_value[0]["updatedAt"].is_number());

        let read_markdown = run_tool(
            &registry,
            &ctx,
            "mc_artifact_read",
            json!({"artifactId": markdown_id.clone()}),
        )
        .await
        .unwrap();
        assert_eq!(read_markdown.content, "# Notes\n\nBody");
        assert_eq!(read_markdown.artifact_operation.as_deref(), Some("read"));

        let tree = json!({
            "schemaVersion":2,
            "components":{"m":{"name":"M","type":"Markdown","props":{"content":"Hi"}}},
            "layout":{"id":"page","type":"Page","children":[{"ref":"m"}]},
            "tray":[]
        });
        let composition = run_tool(
            &registry,
            &ctx,
            "mc_artifact_create",
            json!({"title":"Comp","type":"composition","content": tree.to_string()}),
        )
        .await
        .unwrap();
        assert_eq!(composition.artifact_operation.as_deref(), Some("create"));
        assert!(composition.side_effect_committed);
        let comp_id = composition.artifact_id.clone().unwrap();
        let comp_version = composition.artifact_version_id.clone().unwrap();

        let bad_json = run_tool(
            &registry,
            &ctx,
            "mc_artifact_create",
            json!({"title":"Bad","type":"composition","content":"{oops"}),
        )
        .await
        .unwrap_err();
        assert!(bad_json.message.contains("invalid JSON in content at line"));

        let missing_pool = run_tool(
            &registry,
            &ctx,
            "mc_artifact_create",
            json!({"title":"NoPool","type":"composition","content":"{\"schemaVersion\":2}"}),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_pool.kind, crate::contract::ErrorKind::Invalid);

        let outline = run_tool(
            &registry,
            &ctx,
            "mc_artifact_read",
            json!({"artifactId": comp_id.clone(), "view": "outline"}),
        )
        .await
        .unwrap();
        let outline_value: Value = serde_json::from_str(&outline.content).unwrap();
        assert_eq!(outline_value["baseVersionId"], comp_version);

        let big = "x".repeat(MAX_READ_BYTES + 1024);
        let big_doc = {
            let conn = db.lock().unwrap();
            repo::artifact::create_with_summary(
                &conn,
                &dir,
                &conv_id,
                ArtifactType::Markdown,
                "Big",
                &big,
                None,
                "agent",
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let too_large =
            run_tool(&registry, &ctx, "mc_artifact_read", json!({"artifactId": big_doc.id}))
                .await
                .unwrap_err();
        assert!(too_large.message.contains("512 KiB"));

        let wrong_update = run_tool(
            &registry,
            &ctx,
            "mc_artifact_update",
            json!({"artifactId": comp_id.clone(), "baseVersionId": comp_version.clone(), "content": "x"}),
        )
        .await
        .unwrap_err();
        assert!(wrong_update.message.contains("use artifact.patch"));

        let wrong_patch = run_tool(
            &registry,
            &ctx,
            "mc_artifact_patch",
            json!({
                "artifactId": markdown_id,
                "baseVersionId": markdown_version,
                "operations":[{"op":"setTheme","theme":{"mode":"dark"}}]
            }),
        )
        .await
        .unwrap_err();
        assert!(wrong_patch.message.contains("patch requires an active composition"));

        let patched = run_tool(
            &registry,
            &ctx,
            "mc_artifact_patch",
            json!({
                "artifactId": comp_id.clone(),
                "baseVersionId": comp_version,
                "operations":[{"op":"setTheme","theme":{"mode":"dark"}}]
            }),
        )
        .await
        .unwrap();
        assert_eq!(patched.artifact_operation.as_deref(), Some("update"));
        let new_version = patched.artifact_version_id.unwrap();
        let saved = repo::artifact::read(&db.lock().unwrap(), &dir, &comp_id, Some(&new_version))
            .unwrap();
        assert!(saved.content.contains("dark"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn draft_read_paths_cover_snapshot_success_and_too_large() {
        use crate::contract::{MessageRole, MessageStatus};
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "draft read").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "work",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let dir = std::env::temp_dir().join(format!("musecanvas-art-draft-reads-{}", repo::new_id()));
        let registry = ToolRegistry::new();
        register(&registry, db.clone(), dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: conv.id.clone(),
            assistant_message_id: msg.id.clone(),
            request_id: repo::new_id(),
            call_id: repo::new_id(),
        };
        let drafts = drafts::Drafts::default();
        let token = CancellationToken::new();
        let tree = json!({
            "schemaVersion":2,
            "components":{"m":{"name":"M","type":"Markdown","props":{"content":"Hi"}}},
            "layout":{"id":"page","type":"Page","children":[{"ref":"m"}]},
            "tray":[]
        });

        let mut components = serde_json::Map::new();
        let mut children = Vec::new();
        for index in 0..9 {
            let id = format!("c{index}");
            components.insert(
                id.clone(),
                json!({
                    "name": format!("C{index}"),
                    "type": "Markdown",
                    "props": {"content": "a".repeat(60_000)}
                }),
            );
            children.push(json!({"ref": id}));
        }
        let big_tree = json!({
            "schemaVersion":2,
            "components": components,
            "layout": {"id":"page","type":"Page","children":children},
            "tray":[]
        });

        drafts::ACTIVE
            .scope(drafts.clone(), async {
                let create = registry.resolve_wire_name("mc_artifact_create").unwrap();
                let small = create
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({"title":"Small","type":"composition","content": tree.to_string()}),
                        token.clone(),
                    )
                    .await
                    .unwrap();
                let small_id = small.artifact_id.unwrap();
                let read = registry.resolve_wire_name("mc_artifact_read").unwrap();
                let draft_read = read
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({"artifactId": small_id}),
                        token.clone(),
                    )
                    .await
                    .unwrap();
                assert!(draft_read.summary.contains("草稿"));
                assert_eq!(draft_read.artifact_operation.as_deref(), Some("read"));
                let parsed: Value = serde_json::from_str(&draft_read.content).unwrap();
                assert_eq!(parsed["schemaVersion"], 2);

                let big = create
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({"title":"Big","type":"composition","content": big_tree.to_string()}),
                        token.clone(),
                    )
                    .await
                    .unwrap();
                let big_id = big.artifact_id.unwrap();
                let err = read
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({"artifactId": big_id.clone()}),
                        token.clone(),
                    )
                    .await
                    .unwrap_err();
                assert!(err.message.contains("draft too large"));

                let outlined = read
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({"artifactId": big_id, "view": "outline"}),
                        token.clone(),
                    )
                    .await
                    .unwrap();
                assert!(outlined.summary.contains("草稿"));
                let outline: Value = serde_json::from_str(&outlined.content).unwrap();
                assert_eq!(outline["draftRevision"], 1);
            })
            .await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn patch_with_draft_revision_validates_revision_and_stages_update() {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "draft patch revision").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "work",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let dir = std::env::temp_dir().join(format!("musecanvas-art-draft-patch-{}", repo::new_id()));
        let registry = ToolRegistry::new();
        register(&registry, db, dir.clone()).unwrap();
        let ctx = ToolContext {
            conversation_id: conv.id,
            assistant_message_id: msg.id,
            request_id: repo::new_id(),
            call_id: repo::new_id(),
        };
        let drafts = drafts::Drafts::default();
        let token = CancellationToken::new();
        let tree = json!({
            "schemaVersion":2,
            "components":{"m":{"name":"M","type":"Markdown","props":{"content":"Hi"}}},
            "layout":{"id":"page","type":"Page","children":[{"ref":"m"}]},
            "tray":[]
        });

        drafts::ACTIVE
            .scope(drafts.clone(), async {
                let create = registry.resolve_wire_name("mc_artifact_create").unwrap();
                let staged = create
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({"title":"Staged","type":"composition","content": tree.to_string()}),
                        token.clone(),
                    )
                    .await
                    .unwrap();
                let key = staged.artifact_id.unwrap();
                let patch = registry.resolve_wire_name("mc_artifact_patch").unwrap();
                let stale = patch
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({
                            "artifactId": key.clone(),
                            "baseVersionId": "draft",
                            "draftRevision": 2,
                            "operations":[{"op":"setTheme","theme":{"mode":"dark"}}]
                        }),
                        token.clone(),
                    )
                    .await
                    .unwrap_err();
                assert!(stale.message.contains("草稿已更新"));

                let updated = patch
                    .execute(
                        ToolContext {
                            call_id: repo::new_id(),
                            ..ctx.clone()
                        },
                        json!({
                            "artifactId": key.clone(),
                            "baseVersionId": "draft",
                            "draftRevision": 1,
                            "operations":[{"op":"setTheme","theme":{"mode":"dark"}}]
                        }),
                        token.clone(),
                    )
                    .await
                    .unwrap();
                let value: Value = serde_json::from_str(&updated.content).unwrap();
                assert_eq!(value["draftRevision"], 2);
                assert!(drafts.read(&key).unwrap().unwrap().contains("dark"));
            })
            .await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
