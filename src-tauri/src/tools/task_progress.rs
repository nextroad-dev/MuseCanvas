//! Built-in `task.plan` and `task.update` tools for Agent-managed conversation checklists.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::contract::{AppError, AppResult, TaskStepStatus};
use crate::repo;
use crate::repo::task_progress::StepStatusUpdate;
use async_trait::async_trait;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const TASK_PLAN_TOOL_NAME: &str = "task.plan";
pub const TASK_UPDATE_TOOL_NAME: &str = "task.update";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskPlanArgs {
    title: String,
    steps: Vec<String>,
    #[serde(default)]
    active_step: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskStepUpdateArg {
    seq: u32,
    status: TaskStepStatus,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    side_effect_committed: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskUpdateArgs {
    #[serde(default)]
    task_id: Option<String>,
    updates: Vec<TaskStepUpdateArg>,
}

pub struct TaskPlanTool {
    db: Arc<Mutex<Connection>>,
}

impl TaskPlanTool {
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }
}

pub struct TaskUpdateTool {
    db: Arc<Mutex<Connection>>,
}

impl TaskUpdateTool {
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }
}

pub fn register(registry: &ToolRegistry, db: Arc<Mutex<Connection>>) -> AppResult<()> {
    registry.register(Arc::new(TaskPlanTool::new(db.clone())))?;
    registry.register(Arc::new(TaskUpdateTool::new(db)))
}

fn status_label_zh(status: TaskStepStatus) -> &'static str {
    match status {
        TaskStepStatus::Pending => "待开始",
        TaskStepStatus::Running => "执行中",
        TaskStepStatus::Completed => "已完成",
        TaskStepStatus::Failed => "已失败",
        TaskStepStatus::Cancelled => "已取消",
        TaskStepStatus::Interrupted => "已中断",
    }
}

#[async_trait]
impl AgentTool for TaskPlanTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: TASK_PLAN_TOOL_NAME.into(),
            description: "为当前会话创建或替换一个轻量的多步任务清单（步骤状态需由你后续通过 task.update 显式维护）。".into(),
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
                    },
                    "activeStep": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 12,
                        "description": "可选：创建后立即标记为执行中（running）的步骤序号（从 1 开始）"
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

    fn precheck(&self, context: &ToolContext, arguments: &Value) -> AppResult<()> {
        if let Ok(args) = serde_json::from_value::<TaskPlanArgs>(arguments.clone()) {
            if let Some(active) = args.active_step {
                if active == 0 || (active as usize) > args.steps.len() {
                    return Err(AppError::invalid(format!(
                        "activeStep 必须在 1 到 {} 之间",
                        args.steps.len()
                    )));
                }
            }
        }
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
        let assistant_message_id = (!context.assistant_message_id.trim().is_empty())
            .then_some(context.assistant_message_id.as_str());
        let task = {
            let conn = self
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            repo::task_progress::create_or_replace_plan(
                &conn,
                &context.conversation_id,
                Some(&context.request_id),
                assistant_message_id,
                &args.title,
                &args.steps,
                args.active_step,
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

#[async_trait]
impl AgentTool for TaskUpdateTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: TASK_UPDATE_TOOL_NAME.into(),
            description: "显式更新当前会话任务清单中一个或多个步骤的状态、说明与副作用标记。".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "taskId": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "可选任务 ID；省略时自动更新当前会话最新进行中的任务"
                    },
                    "updates": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 12,
                        "description": "要更新的步骤列表（支持一次调用同时标记上一步完成并启动下一步）",
                        "items": {
                            "type": "object",
                            "properties": {
                                "seq": {
                                    "type": "integer",
                                    "minimum": 1,
                                    "maximum": 12,
                                    "description": "步骤序号（从 1 开始）"
                                },
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "running", "completed", "failed", "cancelled"],
                                    "description": "步骤状态：pending（待开始）、running（执行中）、completed（已完成）、failed（已失败）、cancelled（已取消/跳过）"
                                },
                                "detail": {
                                    "type": "string",
                                    "maxLength": 400,
                                    "description": "可选步骤说明或失败原因；省略时保留原说明，传空字符串可清空"
                                },
                                "sideEffectCommitted": {
                                    "type": "boolean",
                                    "description": "可选：若该步骤已产生不可逆落盘或外部写操作，设为 true（仅增不减）"
                                }
                            },
                            "required": ["seq", "status"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["updates"],
                "additionalProperties": false
            }),
            permission: "更新当前会话任务步骤状态".into(),
            target: "local conversation task list".into(),
            outbound_fields: Vec::new(),
            result_destination: "current model request".into(),
            timeout: Duration::from_secs(5),
            max_result_bytes: 16 * 1024,
        }
    }

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("task update cancelled"));
        }
        let args: TaskUpdateArgs = serde_json::from_value(arguments)?;
        let mapped: Vec<StepStatusUpdate> = args
            .updates
            .into_iter()
            .map(|item| StepStatusUpdate {
                seq: item.seq,
                status: item.status,
                detail: item.detail,
                side_effect_committed: item.side_effect_committed,
            })
            .collect();
        let task = {
            let conn = self
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            repo::task_progress::update_steps(
                &conn,
                &context.conversation_id,
                Some(&context.request_id),
                args.task_id.as_deref(),
                &mapped,
            )?
        };
        let summary = format!(
            "已更新任务进度：{} / {}（{}）",
            task.completed_count,
            task.total_count,
            status_label_zh(task.status)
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
    use crate::contract::{ConversationTask, ErrorKind};
    use crate::tools::validate_arguments;

    fn test_db() -> Arc<Mutex<Connection>> {
        let conn = crate::repo::test_conn();
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn task_plan_and_update_descriptors_and_schemas_are_valid() {
        let db = test_db();
        let registry = ToolRegistry::new();
        register(&registry, db).unwrap();

        let plan_tool = registry.resolve_wire_name("mc_task_plan").unwrap();
        assert_eq!(plan_tool.descriptor.name, TASK_PLAN_TOOL_NAME);

        let update_tool = registry.resolve_wire_name("mc_task_update").unwrap();
        assert_eq!(update_tool.descriptor.name, TASK_UPDATE_TOOL_NAME);

        assert!(validate_arguments(
            &plan_tool.descriptor.input_schema,
            &json!({
                "title": "导出检查",
                "steps": ["读取文件", "校验输出"],
                "activeStep": 1
            })
        )
        .is_ok());

        assert!(validate_arguments(
            &plan_tool.descriptor.input_schema,
            &json!({
                "title": "",
                "steps": ["x"]
            })
        )
        .is_err());

        assert!(validate_arguments(
            &plan_tool.descriptor.input_schema,
            &json!({
                "title": "ok",
                "steps": []
            })
        )
        .is_err());

        assert!(validate_arguments(
            &plan_tool.descriptor.input_schema,
            &json!({
                "title": "ok",
                "steps": ["x"],
                "extra": true
            })
        )
        .is_err());

        assert!(validate_arguments(
            &update_tool.descriptor.input_schema,
            &json!({
                "updates": [
                    { "seq": 1, "status": "completed", "detail": "完成检索" },
                    { "seq": 2, "status": "running", "sideEffectCommitted": false }
                ]
            })
        )
        .is_ok());

        // `interrupted` is system-managed and rejected by schema enum.
        assert!(validate_arguments(
            &update_tool.descriptor.input_schema,
            &json!({
                "updates": [{ "seq": 1, "status": "interrupted" }]
            })
        )
        .is_err());

        assert!(validate_arguments(
            &update_tool.descriptor.input_schema,
            &json!({
                "updates": []
            })
        )
        .is_err());
    }

    #[tokio::test]
    async fn task_plan_and_task_update_execute_roundtrip() {
        let db = test_db();
        let conv_id = {
            let conn = db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Tool roundtrip")
                .unwrap()
                .id
        };
        let registry = ToolRegistry::new();
        register(&registry, db).unwrap();
        let plan_tool = registry.resolve_wire_name("mc_task_plan").unwrap();
        let update_tool = registry.resolve_wire_name("mc_task_update").unwrap();

        let ctx = ToolContext {
            conversation_id: conv_id.clone(),
            assistant_message_id: String::new(),
            request_id: "req-1".into(),
            call_id: "call-plan".into(),
        };
        let cancel = CancellationToken::new();

        let plan_out = plan_tool
            .execute(
                ctx.clone(),
                json!({
                    "title": "生成交互卡片",
                    "steps": ["创建作品", "确认结果"],
                    "activeStep": 1
                }),
                cancel.clone(),
            )
            .await
            .unwrap();
        let planned: ConversationTask =
            serde_json::from_value(serde_json::from_str::<Value>(&plan_out.content).unwrap()["task"].clone())
                .unwrap();
        assert_eq!(planned.steps[0].status, TaskStepStatus::Running);
        assert_eq!(planned.steps[1].status, TaskStepStatus::Pending);

        let update_out = update_tool
            .execute(
                ToolContext {
                    call_id: "call-upd".into(),
                    ..ctx.clone()
                },
                json!({
                    "updates": [
                        { "seq": 1, "status": "completed", "detail": "作品已创建", "sideEffectCommitted": true },
                        { "seq": 2, "status": "completed", "detail": "已交付用户" }
                    ]
                }),
                cancel.clone(),
            )
            .await
            .unwrap();
        let updated: ConversationTask =
            serde_json::from_value(serde_json::from_str::<Value>(&update_out.content).unwrap()["task"].clone())
                .unwrap();
        assert_eq!(updated.status, TaskStepStatus::Completed);
        assert_eq!(updated.completed_count, 2);
        assert!(updated.steps[0].side_effect_committed);
        assert!(update_out.summary.contains("2 / 2"));

        // Updating after completion fails cleanly.
        let err = update_tool
            .execute(
                ctx,
                json!({ "updates": [{ "seq": 1, "status": "running" }] }),
                cancel,
            )
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn status_label_zh_covers_every_step_status() {
        assert_eq!(status_label_zh(TaskStepStatus::Pending), "待开始");
        assert_eq!(status_label_zh(TaskStepStatus::Running), "执行中");
        assert_eq!(status_label_zh(TaskStepStatus::Completed), "已完成");
        assert_eq!(status_label_zh(TaskStepStatus::Failed), "已失败");
        assert_eq!(status_label_zh(TaskStepStatus::Cancelled), "已取消");
        assert_eq!(status_label_zh(TaskStepStatus::Interrupted), "已中断");
    }

    #[test]
    fn precheck_validates_active_step_research_guard_and_poisoned_lock() {
        let db = test_db();
        let conv_id = {
            let conn = db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Precheck")
                .unwrap()
                .id
        };
        let ctx = ToolContext {
            conversation_id: conv_id.clone(),
            assistant_message_id: String::new(),
            request_id: "req-precheck".into(),
            call_id: "call-precheck".into(),
        };
        let tool = TaskPlanTool::new(db.clone());

        let zero = tool
            .precheck(
                &ctx,
                &json!({"title":"T","steps":["a"],"activeStep":0}),
            )
            .unwrap_err();
        assert!(zero.message.contains("activeStep 必须在 1 到 1 之间"));

        let too_high = tool
            .precheck(
                &ctx,
                &json!({"title":"T","steps":["a"],"activeStep":2}),
            )
            .unwrap_err();
        assert!(too_high.message.contains("activeStep 必须在 1 到 1 之间"));

        tool.precheck(&ctx, &json!({"title":"T","steps":["a"],"activeStep":1}))
            .unwrap();

        {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO research_runs (id, conversation_id, mode, stage, created_at, updated_at)
                 VALUES (?1, ?2, 'research', 'searching', ?3, ?3)",
                rusqlite::params![crate::repo::new_id(), conv_id, crate::repo::now_ms()],
            )
            .unwrap();
        }
        let research = tool
            .precheck(&ctx, &json!({"title":"T","steps":["a"]}))
            .unwrap_err();
        assert!(research.message.contains("专题研究任务"));

        let poisoned_db = test_db();
        let poison = poisoned_db.clone();
        assert!(std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison database mutex");
        })
        .join()
        .is_err());
        let poisoned_tool = TaskPlanTool::new(poisoned_db);
        let poisoned = poisoned_tool
            .precheck(&ctx, &json!({"title":"T","steps":["a"]}))
            .unwrap_err();
        assert!(poisoned.message.contains("database lock poisoned"));
    }

    #[tokio::test]
    async fn execute_reports_poisoned_lock_for_plan_and_update() {
        let db = test_db();
        let poison = db.clone();
        assert!(std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison database mutex");
        })
        .join()
        .is_err());
        let ctx = ToolContext {
            conversation_id: "conv".into(),
            assistant_message_id: "msg".into(),
            request_id: "req".into(),
            call_id: "call".into(),
        };

        let plan_err = TaskPlanTool::new(db.clone())
            .execute(
                ctx.clone(),
                json!({"title":"T","steps":["a"]}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(plan_err.message.contains("database lock poisoned"));

        let update_err = TaskUpdateTool::new(db)
            .execute(
                ctx,
                json!({"updates":[{"seq":1,"status":"running"}]}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(update_err.message.contains("database lock poisoned"));
    }
}
