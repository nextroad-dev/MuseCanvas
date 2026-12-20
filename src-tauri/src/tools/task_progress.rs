//! Built-in `task.plan` tool for creating/replacing a lightweight conversation checklist.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::contract::{AppError, AppResult};
use crate::repo;
use async_trait::async_trait;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const TASK_PLAN_TOOL_NAME: &str = "task.plan";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskPlanArgs {
    title: String,
    steps: Vec<String>,
}

pub struct TaskPlanTool {
    db: Arc<Mutex<Connection>>,
}

impl TaskPlanTool {
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }
}

pub fn register(registry: &ToolRegistry, db: Arc<Mutex<Connection>>) -> AppResult<()> {
    registry.register(Arc::new(TaskPlanTool::new(db)))
}

#[async_trait]
impl AgentTool for TaskPlanTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: TASK_PLAN_TOOL_NAME.into(),
            description: "为当前会话创建或替换一个轻量的多步任务清单，用于展示执行进度。".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 120,
                        "description": "任务标题"
                    },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 12,
                        "items": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 120
                        },
                        "description": "按执行顺序排列的步骤列表（1-12 项）"
                    }
                },
                "required": ["title", "steps"],
                "additionalProperties": false
            }),
            permission: "更新当前会话任务清单".into(),
            target: "local conversation task list".into(),
            outbound_fields: Vec::new(),
            result_destination: "current model request".into(),
            timeout: Duration::from_secs(5),
            max_result_bytes: 16 * 1024,
        }
    }

    fn precheck(&self, context: &ToolContext, _arguments: &Value) -> AppResult<()> {
        let conn = self
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        if repo::task_progress::has_active_research_run(&conn, &context.conversation_id)? {
            return Err(AppError::invalid(
                "当前会话有进行中的专题研究任务，请勿重复创建任务清单",
            ));
        }
        Ok(())
    }

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("task plan cancelled"));
        }
        let args: TaskPlanArgs = serde_json::from_value(arguments)?;
        let task = {
            let conn = self
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            repo::task_progress::create_or_replace_plan(
                &conn,
                &context.conversation_id,
                Some(&context.request_id),
                Some(&context.assistant_message_id),
                &args.title,
                &args.steps,
            )?
        };
        let summary = format!(
            "已创建任务计划：{}（{} 步）",
            task.title, task.total_count
        );
        Ok(ToolOutput {
            content: json!({ "task": task }).to_string(),
            summary,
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
    use crate::tools::validate_arguments;

    #[test]
    fn task_plan_descriptor_and_schema_are_valid() {
        let conn = crate::repo::test_conn();
        let db = Arc::new(Mutex::new(conn));
        let registry = ToolRegistry::new();
        register(&registry, db).unwrap();

        let registered = registry.resolve_wire_name("mc_task_plan").unwrap();
        assert_eq!(registered.descriptor.name, TASK_PLAN_TOOL_NAME);

        assert!(validate_arguments(
            &registered.descriptor.input_schema,
            &json!({
                "title": "导出检查",
                "steps": ["读取文件", "校验输出"]
            })
        )
        .is_ok());

        assert!(validate_arguments(
            &registered.descriptor.input_schema,
            &json!({
                "title": "",
                "steps": ["x"]
            })
        )
        .is_err());

        assert!(validate_arguments(
            &registered.descriptor.input_schema,
            &json!({
                "title": "ok",
                "steps": []
            })
        )
        .is_err());

        assert!(validate_arguments(
            &registered.descriptor.input_schema,
            &json!({
                "title": "ok",
                "steps": ["x"],
                "extra": true
            })
        )
        .is_err());
    }
}
