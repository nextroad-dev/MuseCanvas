//! Read-only listing of registered Agent tools. Registration is not authorization.

use crate::contract::{AgentToolInfo, AppResult, ComputePlatformStatus};
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn compute_platform_status() -> ComputePlatformStatus {
    crate::compute::platform_compute_status()
}

#[tauri::command]
pub fn agent_tool_list(state: State<'_, AppState>) -> AppResult<Vec<AgentToolInfo>> {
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
