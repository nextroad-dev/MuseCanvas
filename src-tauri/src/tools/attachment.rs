//! Conversation-scoped, read-only authorized attachment tool (`attachment.read_authorized`).
//!
//! Strictly accepts `assetId` (never a local filesystem path), validates conversation/project
//! authorization via `repo::asset::validate_conversation_asset_access`, extracts an explicit
//! slice within `DEFAULT_SEND_CHAR_BUDGET`, and NEVER leaks local filesystem paths.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::attachments::extract::extract_slice_sync;
use crate::attachments::limits::DEFAULT_SEND_CHAR_BUDGET;
use crate::attachments::store::read_object_bytes;
use crate::commands::attachment::map_selector_to_internal;
use crate::contract::{AppError, AppResult, AssetKind, AssetSliceSelector};
use crate::repo::asset::{self, contract_to_sniff_kind};
use async_trait::async_trait;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const TOOL_NAME: &str = "attachment.read_authorized";
const MAX_RESULT_BYTES: usize = 64 * 1024;
const TOOL_TIMEOUT: Duration = Duration::from_secs(20);

pub struct AttachmentReadAuthorizedTool {
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
}

impl AttachmentReadAuthorizedTool {
    pub fn new(db: Arc<Mutex<Connection>>, data_dir: PathBuf) -> Self {
        Self { db, data_dir }
    }
}

pub fn register(
    registry: &ToolRegistry,
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
) -> AppResult<()> {
    registry.register(Arc::new(AttachmentReadAuthorizedTool::new(db, data_dir)))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReadAuthorizedArgs {
    #[serde(default)]
    asset_id: Option<String>,
    #[serde(default)]
    page_start: Option<u32>,
    #[serde(default)]
    page_end: Option<u32>,
    #[serde(default)]
    sheet_name: Option<String>,
    #[serde(default)]
    row_start: Option<u32>,
    #[serde(default)]
    row_end: Option<u32>,
    #[serde(default)]
    col_start: Option<u32>,
    #[serde(default)]
    col_end: Option<u32>,
    #[serde(default)]
    line_start: Option<u32>,
    #[serde(default)]
    line_end: Option<u32>,
}

impl ReadAuthorizedArgs {
    fn to_selector(&self) -> AssetSliceSelector {
        AssetSliceSelector {
            page_start: self.page_start,
            page_end: self.page_end,
            sheet_name: self.sheet_name.clone(),
            row_start: self.row_start,
            row_end: self.row_end,
            col_start: self.col_start,
            col_end: self.col_end,
            line_start: self.line_start,
            line_end: self.line_end,
            include_as_image: false,
        }
    }
}

fn input_schema() -> Value {
    json!({
        "type": "object",
        "description": "按授权资产 ID 读取当前会话已授权的本地附件内容；不接受任何本地文件路径。省略 assetId 时列出当前会话可读取的授权文件清单。",
        "properties": {
            "assetId": {
                "type": "string",
                "minLength": 1,
                "description": "已授权附件的 assetId（由用户发送或项目上下文授权）。省略时返回当前会话已授权文件列表。"
            },
            "pageStart": {
                "type": "integer",
                "minimum": 1,
                "description": "PDF 起始页码（从 1 开始）。"
            },
            "pageEnd": {
                "type": "integer",
                "minimum": 1,
                "description": "PDF 结束页码（含）。"
            },
            "sheetName": {
                "type": "string",
                "minLength": 1,
                "description": "XLSX 工作表名称（或从 0 开始的工作表序号字符串）。"
            },
            "rowStart": {
                "type": "integer",
                "minimum": 1,
                "description": "CSV/XLSX 起始行号（从 1 开始）。"
            },
            "rowEnd": {
                "type": "integer",
                "minimum": 1,
                "description": "CSV/XLSX 结束行号（含）。"
            },
            "colStart": {
                "type": "integer",
                "minimum": 1,
                "description": "CSV/XLSX 起始列号（从 1 开始）。"
            },
            "colEnd": {
                "type": "integer",
                "minimum": 1,
                "description": "CSV/XLSX 结束列号（含）。"
            },
            "lineStart": {
                "type": "integer",
                "minimum": 1,
                "description": "TXT/MD 起始行号，或 DOCX 起始段落号（从 1 开始）。"
            },
            "lineEnd": {
                "type": "integer",
                "minimum": 1,
                "description": "TXT/MD 结束行号，或 DOCX 结束段落号（含）。"
            }
        },
        "additionalProperties": false
    })
}

fn truncate_to_char_budget(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_owned(), false);
    }
    let truncated: String = text.chars().take(max_chars).collect();
    (truncated, true)
}

#[async_trait]
impl AgentTool for AttachmentReadAuthorizedTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: TOOL_NAME.to_owned(),
            description: "只读读取当前会话已授权的本地附件切片（仅支持 assetId，禁止文件路径）。省略 assetId 可列出当前会话授权的文件列表。"
                .to_owned(),
            input_schema: input_schema(),
            permission: "读取当前会话已授权的附件内容".to_owned(),
            target: "local authorized attachment store".to_owned(),
            outbound_fields: vec!["assetId".to_owned()],
            result_destination: "current model request".to_owned(),
            timeout: TOOL_TIMEOUT,
            max_result_bytes: MAX_RESULT_BYTES,
        }
    }

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        let args: ReadAuthorizedArgs = serde_json::from_value(arguments).map_err(|e| {
            AppError::invalid(format!("attachment.read_authorized 参数无效：{e}"))
        })?;

        let target_asset_id = args
            .asset_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        // Mode 1: no assetId -> list authorized files for this conversation (zero local paths).
        let Some(asset_id) = target_asset_id else {
            let items = {
                let conn = self
                    .db
                    .lock()
                    .map_err(|_| AppError::internal("database lock poisoned"))?;
                asset::list_authorized_for_conversation(&conn, &context.conversation_id)?
            };
            let list_json: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "assetId": item.asset.id,
                        "fileName": item.display_name,
                        "kind": item.asset.kind.as_str(),
                        "mime": item.asset.mime,
                        "sizeBytes": item.asset.size_bytes,
                        "source": item.source,
                        "lastSlice": item.last_slice,
                    })
                })
                .collect();
            let needs_disambiguation = items.len() > 1;
            let message = if items.is_empty() {
                "当前会话没有已授权的附件文件。请提示用户先上传并确认附件，或在项目资料中开启「用于对话」。"
            } else if needs_disambiguation {
                "当前会话有多个已授权文件，请明确指定其中一个 assetId 再读取内容。"
            } else {
                "当前会话有 1 个已授权文件，可使用其 assetId 读取切片内容。"
            };
            let payload = json!({
                "count": items.len(),
                "needsDisambiguation": needs_disambiguation,
                "message": message,
                "files": list_json,
            });
            return Ok(ToolOutput {
                content: serde_json::to_string_pretty(&payload)?,
                summary: format!("已列出 {} 个当前会话授权附件", items.len()),
                side_effect_committed: false,
                artifact_id: None,
                artifact_version_id: None,
                artifact_title: None,
                artifact_type: None,
                artifact_operation: None,
                compute_result: None,
            });
        };

        // Mode 2: assetId provided -> strictly validate authorization and extract slice.
        let (record, rel_path, sniff_kind) = {
            let conn = self
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            let validated = asset::validate_conversation_asset_access(
                &conn,
                &context.conversation_id,
                &asset_id,
            )?;
            let (_, rel) = asset::get_with_path(&conn, &validated.id)?;
            let sniff = contract_to_sniff_kind(validated.kind, &validated.mime)?;
            (validated, rel, sniff)
        };

        if record.kind == AssetKind::Image {
            let payload = json!({
                "assetId": record.id,
                "fileName": record.original_name,
                "kind": record.kind.as_str(),
                "mime": record.mime,
                "sizeBytes": record.size_bytes,
                "truncated": false,
                "content": null,
                "message": "该附件为图片文件，请使用支持视觉能力的模型在用户消息中直接附带图片查看。",
            });
            return Ok(ToolOutput {
                content: serde_json::to_string_pretty(&payload)?,
                summary: format!("图片附件「{}」不支持文本提取", record.original_name),
                side_effect_committed: false,
                artifact_id: None,
                artifact_version_id: None,
                artifact_title: None,
                artifact_type: None,
                artifact_operation: None,
                compute_result: None,
            });
        }

        let bytes = read_object_bytes(&self.data_dir, &rel_path, &record.sha256)?;
        let selector = args.to_selector();
        let selection = map_selector_to_internal(sniff_kind, &selector, &bytes)?;
        let orig_name = record.original_name.clone();
        let cancel_tok = cancel.clone();

        let extracted = tokio::task::spawn_blocking(move || {
            extract_slice_sync(&bytes, sniff_kind, &orig_name, &selection, Some(&cancel_tok))
        })
        .await
        .map_err(|e| AppError::internal(format!("提取授权附件切片失败：{e}")))??;

        let raw_text = extracted.text_content.unwrap_or_default();
        let (bounded_text, truncated) =
            truncate_to_char_budget(&raw_text, DEFAULT_SEND_CHAR_BUDGET);
        let mut warnings = extracted.warnings;
        if truncated {
            warnings.push(format!(
                "内容超过单次字符预算（{} 字符），已截断；请缩小页码、行号或行列范围后重试。",
                DEFAULT_SEND_CHAR_BUDGET
            ));
        }

        let payload = json!({
            "assetId": record.id,
            "fileName": record.original_name,
            "kind": record.kind.as_str(),
            "locator": extracted.locator,
            "charCount": bounded_text.chars().count(),
            "totalSliceChars": raw_text.chars().count(),
            "truncated": truncated,
            "warnings": warnings,
            "content": bounded_text,
        });

        Ok(ToolOutput {
            content: serde_json::to_string_pretty(&payload)?,
            summary: if truncated {
                format!("已读取「{}」（已按预算截断）", record.original_name)
            } else {
                format!("已读取「{}」切片内容", record.original_name)
            },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments::sniff::AssetKind as SniffKind;
    use crate::attachments::store::store_bytes;
    use crate::contract::{AssetParseStatus, MessageRole, MessageStatus};
    use crate::repo::{self, conversation, message, new_id};

    fn make_ctx(conversation_id: &str) -> ToolContext {
        ToolContext {
            conversation_id: conversation_id.to_owned(),
            assistant_message_id: new_id(),
            request_id: new_id(),
            call_id: new_id(),
        }
    }

    #[tokio::test]
    async fn registers_strict_schema_lists_authorized_reads_slice_and_blocks_cross_session() {
        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-att-tool-{}", new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();

        let conn = repo::test_conn();
        let conv1 = conversation::create(&conn, "会话1").unwrap();
        let conv2 = conversation::create(&conn, "会话2").unwrap();
        let msg1 = message::insert(
            &conn,
            &conv1.id,
            MessageRole::User,
            "请读附件",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let msg2 = message::insert(
            &conn,
            &conv2.id,
            MessageRole::User,
            "另一个会话",
            MessageStatus::Done,
            None,
        )
        .unwrap();

        let content1 = "第一行标题\n第二行营收 1200\n第三行利润 300\n".as_bytes();
        let stored1 = store_bytes(&data_dir, content1, SniffKind::Text).unwrap();
        let asset1 = asset::upsert_by_sha256(
            &conn,
            asset::UpsertAssetInput {
                sha256: &stored1.sha256,
                original_name: "财务摘要.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: stored1.size_bytes,
                relative_path: &stored1.relative_path,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        asset::attach_to_message(&conn, &msg1.id, &asset1.id, Some("F1"), None, true).unwrap();

        let content2 = "私密内容不应泄露".as_bytes();
        let stored2 = store_bytes(&data_dir, content2, SniffKind::Text).unwrap();
        let asset2 = asset::upsert_by_sha256(
            &conn,
            asset::UpsertAssetInput {
                sha256: &stored2.sha256,
                original_name: "其他会话机密.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: stored2.size_bytes,
                relative_path: &stored2.relative_path,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        asset::attach_to_message(&conn, &msg2.id, &asset2.id, Some("F1"), None, true).unwrap();

        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        register(&registry, db.clone(), data_dir.clone()).unwrap();
        let tool = registry.resolve_wire_name("mc_attachment_read_authorized").unwrap();

        // 1. Omitted assetId lists ONLY conv1's authorized file and leaks zero local paths.
        let listed = tool
            .execute(make_ctx(&conv1.id), json!({}), CancellationToken::new())
            .await
            .unwrap();
        assert!(listed.compute_result.is_none());
        assert!(listed.content.contains("财务摘要.txt"));
        assert!(!listed.content.contains("其他会话机密.txt"));
        assert!(!listed.content.contains("relativePath"));
        assert!(!listed.content.contains("attachments/objects/"));

        // 2. Reading authorized asset with slice returns expected lines and zero local paths.
        let read_ok = tool
            .execute(
                make_ctx(&conv1.id),
                json!({"assetId": asset1.id, "lineStart": 2, "lineEnd": 3}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let parsed: Value = serde_json::from_str(&read_ok.content).unwrap();
        assert_eq!(parsed["fileName"], "财务摘要.txt");
        assert_eq!(parsed["truncated"], false);
        assert!(parsed["content"].as_str().unwrap().contains("第二行营收 1200"));
        assert!(!read_ok.content.contains("attachments/objects/"));

        // 3. Cross-session access is strictly rejected.
        let err = tool
            .execute(
                make_ctx(&conv1.id),
                json!({"assetId": asset2.id}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(err.message.contains("无权访问"));

        // 4. File path argument is rejected by `deny_unknown_fields`.
        assert!(tool
            .execute(
                make_ctx(&conv1.id),
                json!({"filePath": "/etc/passwd"}),
                CancellationToken::new(),
            )
            .await
            .is_err());

        // 5. Revoked asset is blocked immediately.
        {
            let conn = db.lock().unwrap();
            assert!(asset::revoke_for_conversation(&conn, &conv1.id, &asset1.id).unwrap());
        }
        assert!(tool
            .execute(
                make_ctx(&conv1.id),
                json!({"assetId": asset1.id}),
                CancellationToken::new(),
            )
            .await
            .is_err());

        std::fs::remove_dir_all(&data_dir).unwrap();
    }

    #[tokio::test]
    async fn tool_truncates_content_exceeding_char_budget() {
        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-att-trunc-{}", new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();

        let conn = repo::test_conn();
        let conv = conversation::create(&conn, "大文件会话").unwrap();
        let big = "甲".repeat(DEFAULT_SEND_CHAR_BUDGET + 500);
        let stored = store_bytes(&data_dir, big.as_bytes(), SniffKind::Text).unwrap();
        let asset_rec = asset::upsert_by_sha256(
            &conn,
            asset::UpsertAssetInput {
                sha256: &stored.sha256,
                original_name: "长文本.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: stored.size_bytes,
                relative_path: &stored.relative_path,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();

        let db = Arc::new(Mutex::new(conn));
        let tool = AttachmentReadAuthorizedTool::new(db, data_dir.clone());
        let out = tool
            .execute(
                make_ctx(&conv.id),
                json!({"assetId": asset_rec.id, "lineStart": 1, "lineEnd": 10}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let parsed: Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(parsed["truncated"], true);
        assert_eq!(parsed["charCount"], DEFAULT_SEND_CHAR_BUDGET);

        std::fs::remove_dir_all(&data_dir).unwrap();
    }

    #[tokio::test]
    async fn poisoned_database_lock_is_reported_in_list_and_read_modes() {
        let db = Arc::new(Mutex::new(repo::test_conn()));
        let poison = db.clone();
        assert!(std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison database mutex");
        })
        .join()
        .is_err());

        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-att-poison-{}", new_id()));
        let tool = AttachmentReadAuthorizedTool::new(db, data_dir);
        let ctx = make_ctx("conv-poison");

        let list_err = tool
            .execute(ctx.clone(), json!({}), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(list_err.message.contains("database lock poisoned"));

        let read_err = tool
            .execute(
                ctx,
                json!({"assetId": "asset-1"}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(read_err.message.contains("database lock poisoned"));
    }

    #[tokio::test]
    async fn canceled_extraction_propagates_error_from_background_task() {
        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("musecanvas-att-cancel-{}", new_id()));
        std::fs::create_dir_all(&data_dir).unwrap();

        let conn = repo::test_conn();
        let conv = conversation::create(&conn, "取消提取").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "请读附件",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let stored = store_bytes(&data_dir, "第一行\n第二行\n".as_bytes(), SniffKind::Text).unwrap();
        let asset_rec = asset::upsert_by_sha256(
            &conn,
            asset::UpsertAssetInput {
                sha256: &stored.sha256,
                original_name: "取消.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: stored.size_bytes,
                relative_path: &stored.relative_path,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        asset::attach_to_message(&conn, &msg.id, &asset_rec.id, Some("F1"), None, true).unwrap();

        let tool = AttachmentReadAuthorizedTool::new(Arc::new(Mutex::new(conn)), data_dir.clone());
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = tool
            .execute(
                make_ctx(&conv.id),
                json!({"assetId": asset_rec.id, "lineStart": 1, "lineEnd": 2}),
                cancel,
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);

        std::fs::remove_dir_all(&data_dir).unwrap();
    }
}
