//! Tauri commands for project spaces, versioned instructions, conversation membership,
//! and project asset bindings.

use crate::commands::conversation::lock_db;
use crate::contract::{
    AppResult, AssetSliceSelector, Conversation, Project, ProjectAssetBinding,
    ProjectDeleteImpact, ProjectDeleteResult, ProjectDetail, ProjectInstructionRevision,
    ProjectStyleOverride, ProjectSummary,
};
use crate::projects;
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn project_list(
    state: State<'_, AppState>,
    include_archived: Option<bool>,
) -> AppResult<Vec<ProjectSummary>> {
    projects::repo::list(&*lock_db(&state)?, include_archived.unwrap_or(false))
}

#[tauri::command]
pub fn project_get(state: State<'_, AppState>, project_id: String) -> AppResult<ProjectDetail> {
    projects::repo::get_detail(&*lock_db(&state)?, &project_id)
}

#[tauri::command]
pub fn project_create(
    state: State<'_, AppState>,
    name: String,
    description: Option<String>,
    initial_instructions: Option<String>,
    icon: Option<String>,
) -> AppResult<Project> {
    projects::repo::create_with_icon(
        &*lock_db(&state)?,
        &name,
        description.as_deref(),
        initial_instructions.as_deref(),
        icon.as_deref(),
    )
}

#[tauri::command]
pub fn project_update_icon(
    state: State<'_, AppState>,
    project_id: String,
    icon: String,
) -> AppResult<Project> {
    projects::repo::update_icon(&*lock_db(&state)?, &project_id, &icon)
}

#[tauri::command]
pub fn project_rename(
    state: State<'_, AppState>,
    project_id: String,
    name: String,
) -> AppResult<Project> {
    projects::repo::rename(&*lock_db(&state)?, &project_id, &name)
}

#[tauri::command]
pub fn project_update_description(
    state: State<'_, AppState>,
    project_id: String,
    description: String,
) -> AppResult<Project> {
    projects::repo::update_description(&*lock_db(&state)?, &project_id, &description)
}

#[tauri::command]
pub fn project_set_archived(
    state: State<'_, AppState>,
    project_id: String,
    archived: bool,
) -> AppResult<Project> {
    projects::repo::set_archived(&*lock_db(&state)?, &project_id, archived)
}

#[tauri::command]
pub fn project_update_style_override(
    state: State<'_, AppState>,
    project_id: String,
    style_override: Option<ProjectStyleOverride>,
) -> AppResult<Project> {
    projects::repo::update_style_override(&*lock_db(&state)?, &project_id, style_override.as_ref())
}

#[tauri::command]
pub fn project_delete_impact(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<ProjectDeleteImpact> {
    projects::repo::delete_impact(&*lock_db(&state)?, &project_id)
}

#[tauri::command]
pub fn project_delete(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<ProjectDeleteResult> {
    projects::repo::delete(&*lock_db(&state)?, &project_id)
}

#[tauri::command]
pub fn project_update_instructions(
    state: State<'_, AppState>,
    project_id: String,
    content: String,
) -> AppResult<ProjectInstructionRevision> {
    projects::repo::update_instructions(&*lock_db(&state)?, &project_id, &content)
}

#[tauri::command]
pub fn project_list_instruction_revisions(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<Vec<ProjectInstructionRevision>> {
    projects::repo::list_instruction_revisions(&*lock_db(&state)?, &project_id)
}

#[tauri::command]
pub fn project_move_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
    project_id: Option<String>,
) -> AppResult<Conversation> {
    projects::repo::move_conversation(&*lock_db(&state)?, &conversation_id, project_id.as_deref())
}

#[tauri::command]
pub fn project_list_assets(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<Vec<ProjectAssetBinding>> {
    projects::repo::list_assets(&*lock_db(&state)?, &project_id)
}

#[tauri::command]
pub fn project_attach_asset(
    state: State<'_, AppState>,
    project_id: String,
    asset_id: String,
    display_name: Option<String>,
    selected_slice: Option<AssetSliceSelector>,
    selected_for_context: Option<bool>,
) -> AppResult<ProjectAssetBinding> {
    projects::repo::attach_asset(
        &*lock_db(&state)?,
        &project_id,
        &asset_id,
        display_name.as_deref(),
        selected_slice.as_ref(),
        selected_for_context.unwrap_or(false),
    )
}

#[tauri::command]
pub fn project_detach_asset(
    state: State<'_, AppState>,
    project_id: String,
    asset_id: String,
) -> AppResult<u32> {
    projects::repo::detach_asset(&*lock_db(&state)?, &project_id, &asset_id)
}

#[tauri::command]
pub fn project_set_asset_selected(
    state: State<'_, AppState>,
    project_id: String,
    asset_id: String,
    selected_for_context: bool,
    selected_slice: Option<AssetSliceSelector>,
) -> AppResult<ProjectAssetBinding> {
    projects::repo::set_asset_selected(
        &*lock_db(&state)?,
        &project_id,
        &asset_id,
        selected_for_context,
        selected_slice.as_ref(),
    )
}
