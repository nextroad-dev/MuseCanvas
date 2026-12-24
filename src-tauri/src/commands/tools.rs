//! Read-only listing of registered Agent tools. Registration is not authorization.

use crate::contract::{AgentToolInfo, AppResult, ComputePlatformStatus};
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn compute_platform_status() -> ComputePlatformStatus {
    compute_platform_status_impl()
}

fn compute_platform_status_impl() -> ComputePlatformStatus {
    crate::compute::platform_compute_status()
}

#[tauri::command]
pub fn agent_tool_list(state: State<'_, AppState>) -> AppResult<Vec<AgentToolInfo>> {
    agent_tool_list_impl(&state)
}

fn agent_tool_list_impl(state: &AppState) -> AppResult<Vec<AgentToolInfo>> {
    state
        .tools
        .list()?
        .into_iter()
        .map(|tool| {
            Ok(AgentToolInfo {
                name: tool.name,
                description: tool.description,
                permission: tool.permission,
                target: tool.target,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AppResult, InMemoryCredentialStore};
    use crate::repo;
    use crate::tools::{AgentTool, ToolContext, ToolDescriptor, ToolOutput};
    use async_trait::async_trait;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    struct DummyTool;

    #[async_trait]
    impl AgentTool for DummyTool {
        fn descriptor(&self) -> ToolDescriptor {
            ToolDescriptor {
                name: "test.echo".into(),
                description: "Echo test tool".into(),
                input_schema: json!({"type": "object"}),
                permission: "read".into(),
                target: "local".into(),
                outbound_fields: Vec::new(),
                result_destination: "tool".into(),
                timeout: Duration::from_secs(1),
                max_result_bytes: 1024,
            }
        }

        async fn execute(
            &self,
            _context: ToolContext,
            _arguments: Value,
            _cancel: CancellationToken,
        ) -> AppResult<ToolOutput> {
            unreachable!("listing tools must not execute handlers")
        }
    }

    #[test]
    fn platform_status_and_tool_listing_commands() {
        let status = compute_platform_status_impl();
        assert_eq!(status.platform, std::env::consts::OS);
        assert_eq!(compute_platform_status().platform, std::env::consts::OS);
        if status.available {
            assert!(status.runtime_name.is_some());
            assert!(status.reason.is_none());
        } else {
            assert!(status.reason.is_some());
        }

        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        assert!(agent_tool_list_impl(&state).unwrap().is_empty());

        state.tools.register(Arc::new(DummyTool)).unwrap();
        let tools = agent_tool_list_impl(&state).unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "test.echo");
        assert_eq!(tools[0].description, "Echo test tool");
        assert_eq!(tools[0].permission, "read");
        assert_eq!(tools[0].target, "local");
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::repo;
    use std::sync::Arc;
    use tauri::State;

    #[test]
    fn agent_tool_list_wrapper_delegates_to_registry() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        let state_ref: State<'_, AppState> =
            unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(&state) };
        assert!(agent_tool_list(state_ref).unwrap().is_empty());
    }
}
