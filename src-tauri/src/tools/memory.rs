//! Built-in tool for proposing explicit user memories.
//!
//! This tool NEVER writes directly to `user_memories`. It only creates a pending
//! `MemoryProposal` record that the user must explicitly confirm or reject.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::contract::{AppError, AppResult, MemoryCategory};
use crate::repo;
use async_trait::async_trait;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const MEMORY_PROPOSE_TOOL_NAME: &str = "memory.propose";

pub fn register(registry: &ToolRegistry, db: Arc<Mutex<Connection>>) -> AppResult<()> {
    registry.register(Arc::new(MemoryProposeTool { db }))
}

pub struct MemoryProposeTool {
    db: Arc<Mutex<Connection>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MemoryProposeArgs {
    category: MemoryCategory,
    content: String,
}

#[async_trait]
impl AgentTool for MemoryProposeTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: MEMORY_PROPOSE_TOOL_NAME.into(),
            description: "向用户提议保存一条长期偏好记忆（如称呼、语言、回答风格或其他明确偏好）。本工具不会直接保存记忆，只会生成待用户确认的提议卡片。禁止用于保存密钥、密码、令牌或推测性的敏感信息。".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "enum": ["name", "language", "style", "preference"],
                        "description": "记忆分类：name（称呼）、language（语言）、style（风格）、preference（偏好）"
                    },
                    "content": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 200,
                        "description": "简洁的用户偏好描述（1-200 字符，不含换行、密钥或密码）"
                    }
                },
                "required": ["category", "content"],
                "additionalProperties": false
            }),
            permission: "Create pending local memory proposal (requires user confirmation)".into(),
            target: "local SQLite memory_proposals table".into(),
            outbound_fields: Vec::new(),
            result_destination: "current conversation confirmation card".into(),
            timeout: Duration::from_secs(5),
            max_result_bytes: 8 * 1024,
        }
    }

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("memory.propose cancelled"));
        }
        let args: MemoryProposeArgs = serde_json::from_value(arguments)
            .map_err(|e| AppError::invalid(format!("invalid memory.propose arguments: {e}")))?;

        let proposal = {
            let conn = self
                .db
                .lock()
                .map_err(|e| AppError::internal(format!("database lock poisoned: {e}")))?;
            repo::memory::create_proposal(
                &conn,
                &context.conversation_id,
                Some(&context.assistant_message_id),
                args.category,
                &args.content,
            )?
        };

        let payload = json!({ "proposal": proposal });
        let content = serde_json::to_string(&payload)?;
        Ok(ToolOutput {
            content,
            summary: format!("已生成待确认记忆提议（{}）", proposal.category.as_str()),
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
    use crate::contract::MemoryProposalStatus;

    #[tokio::test]
    async fn memory_propose_tool_only_creates_pending_proposal() {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Tool test").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "",
            crate::contract::MessageStatus::Streaming,
            None,
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        register(&registry, db.clone()).unwrap();

        let defs = registry
            .definitions_for(&[MEMORY_PROPOSE_TOOL_NAME.into()])
            .unwrap();
        assert_eq!(defs.len(), 1);
        let tool = registry.resolve_wire_name(&defs[0].name).unwrap();

        let output = tool
            .execute(
                ToolContext {
                    conversation_id: conv.id.clone(),
                    assistant_message_id: msg.id.clone(),
                    request_id: "req-1".into(),
                    call_id: "call-1".into(),
                },
                json!({ "category": "name", "content": "称呼我为 Jude" }),
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert!(!output.side_effect_committed);
        assert!(output.compute_result.is_none());
        let parsed: Value = serde_json::from_str(&output.content).unwrap();
        let proposal: crate::contract::MemoryProposal =
            serde_json::from_value(parsed["proposal"].clone()).unwrap();
        assert_eq!(proposal.status, MemoryProposalStatus::Pending);
        assert_eq!(proposal.proposed_content, "称呼我为 Jude");

        // Must NOT write directly to user_memories.
        let conn = db.lock().unwrap();
        assert!(repo::memory::list(&conn).unwrap().is_empty());
        assert_eq!(
            repo::memory::list_pending_proposals(&conn, &conv.id)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn memory_propose_tool_rejects_secret_values() {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "Secret test").unwrap();
        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        register(&registry, db).unwrap();
        let defs = registry
            .definitions_for(&[MEMORY_PROPOSE_TOOL_NAME.into()])
            .unwrap();
        let tool = registry.resolve_wire_name(&defs[0].name).unwrap();

        let err = tool
            .execute(
                ToolContext {
                    conversation_id: conv.id,
                    assistant_message_id: "msg-2".into(),
                    request_id: "req-2".into(),
                    call_id: "call-2".into(),
                },
                json!({ "category": "preference", "content": "API key sk-1234567890abcdef" }),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
    }

    #[tokio::test]
    async fn memory_propose_tool_reports_invalid_arguments_and_poisoned_lock() {
        let registry = ToolRegistry::new();
        let db = Arc::new(Mutex::new(repo::test_conn()));
        register(&registry, db.clone()).unwrap();
        let tool = registry.resolve_wire_name("mc_memory_propose").unwrap();
        let context = ToolContext {
            conversation_id: "conv".into(),
            assistant_message_id: "msg".into(),
            request_id: "req".into(),
            call_id: "call".into(),
        };

        let invalid = tool
            .execute(
                context.clone(),
                json!({ "category": "name" }),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(invalid.kind, crate::contract::ErrorKind::Invalid);
        assert!(invalid.message.contains("invalid memory.propose arguments"));

        let poison = db.clone();
        assert!(std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison database mutex");
        })
        .join()
        .is_err());

        let poisoned = tool
            .execute(
                context,
                json!({ "category": "name", "content": "称呼我为 Jude" }),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(poisoned.message.contains("database lock poisoned"));
    }
}
