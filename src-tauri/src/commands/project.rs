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
    project_list_impl(&state, include_archived)
}

fn project_list_impl(
    state: &AppState,
    include_archived: Option<bool>,
) -> AppResult<Vec<ProjectSummary>> {
    projects::repo::list(&*lock_db(state)?, include_archived.unwrap_or(false))
}

#[tauri::command]
pub fn project_get(state: State<'_, AppState>, project_id: String) -> AppResult<ProjectDetail> {
    project_get_impl(&state, &project_id)
}

fn project_get_impl(state: &AppState, project_id: &str) -> AppResult<ProjectDetail> {
    projects::repo::get_detail(&*lock_db(state)?, project_id)
}

#[tauri::command]
pub fn project_create(
    state: State<'_, AppState>,
    name: String,
    description: Option<String>,
    initial_instructions: Option<String>,
    icon: Option<String>,
) -> AppResult<Project> {
    project_create_impl(
        &state,
        &name,
        description.as_deref(),
        initial_instructions.as_deref(),
        icon.as_deref(),
    )
}

fn project_create_impl(
    state: &AppState,
    name: &str,
    description: Option<&str>,
    initial_instructions: Option<&str>,
    icon: Option<&str>,
) -> AppResult<Project> {
    projects::repo::create_with_icon(
        &*lock_db(state)?,
        name,
        description,
        initial_instructions,
        icon,
    )
}

#[tauri::command]
pub fn project_update_icon(
    state: State<'_, AppState>,
    project_id: String,
    icon: String,
) -> AppResult<Project> {
    project_update_icon_impl(&state, &project_id, &icon)
}

fn project_update_icon_impl(
    state: &AppState,
    project_id: &str,
    icon: &str,
) -> AppResult<Project> {
    projects::repo::update_icon(&*lock_db(state)?, project_id, icon)
}

#[tauri::command]
pub fn project_rename(
    state: State<'_, AppState>,
    project_id: String,
    name: String,
) -> AppResult<Project> {
    project_rename_impl(&state, &project_id, &name)
}

fn project_rename_impl(state: &AppState, project_id: &str, name: &str) -> AppResult<Project> {
    projects::repo::rename(&*lock_db(state)?, project_id, name)
}

#[tauri::command]
pub fn project_update_description(
    state: State<'_, AppState>,
    project_id: String,
    description: String,
) -> AppResult<Project> {
    project_update_description_impl(&state, &project_id, &description)
}

fn project_update_description_impl(
    state: &AppState,
    project_id: &str,
    description: &str,
) -> AppResult<Project> {
    projects::repo::update_description(&*lock_db(state)?, project_id, description)
}

#[tauri::command]
pub fn project_set_archived(
    state: State<'_, AppState>,
    project_id: String,
    archived: bool,
) -> AppResult<Project> {
    project_set_archived_impl(&state, &project_id, archived)
}

fn project_set_archived_impl(
    state: &AppState,
    project_id: &str,
    archived: bool,
) -> AppResult<Project> {
    projects::repo::set_archived(&*lock_db(state)?, project_id, archived)
}

#[tauri::command]
pub fn project_update_style_override(
    state: State<'_, AppState>,
    project_id: String,
    style_override: Option<ProjectStyleOverride>,
) -> AppResult<Project> {
    project_update_style_override_impl(&state, &project_id, style_override.as_ref())
}

fn project_update_style_override_impl(
    state: &AppState,
    project_id: &str,
    style_override: Option<&ProjectStyleOverride>,
) -> AppResult<Project> {
    projects::repo::update_style_override(&*lock_db(state)?, project_id, style_override)
}

#[tauri::command]
pub fn project_delete_impact(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<ProjectDeleteImpact> {
    project_delete_impact_impl(&state, &project_id)
}

fn project_delete_impact_impl(
    state: &AppState,
    project_id: &str,
) -> AppResult<ProjectDeleteImpact> {
    projects::repo::delete_impact(&*lock_db(state)?, project_id)
}

#[tauri::command]
pub fn project_delete(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<ProjectDeleteResult> {
    project_delete_impl(&state, &project_id)
}

fn project_delete_impl(state: &AppState, project_id: &str) -> AppResult<ProjectDeleteResult> {
    projects::repo::delete(&*lock_db(state)?, project_id)
}

#[tauri::command]
pub fn project_update_instructions(
    state: State<'_, AppState>,
    project_id: String,
    content: String,
) -> AppResult<ProjectInstructionRevision> {
    project_update_instructions_impl(&state, &project_id, &content)
}

fn project_update_instructions_impl(
    state: &AppState,
    project_id: &str,
    content: &str,
) -> AppResult<ProjectInstructionRevision> {
    projects::repo::update_instructions(&*lock_db(state)?, project_id, content)
}

#[tauri::command]
pub fn project_list_instruction_revisions(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<Vec<ProjectInstructionRevision>> {
    project_list_instruction_revisions_impl(&state, &project_id)
}

fn project_list_instruction_revisions_impl(
    state: &AppState,
    project_id: &str,
) -> AppResult<Vec<ProjectInstructionRevision>> {
    projects::repo::list_instruction_revisions(&*lock_db(state)?, project_id)
}

#[tauri::command]
pub fn project_move_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
    project_id: Option<String>,
) -> AppResult<Conversation> {
    project_move_conversation_impl(&state, &conversation_id, project_id.as_deref())
}

fn project_move_conversation_impl(
    state: &AppState,
    conversation_id: &str,
    project_id: Option<&str>,
) -> AppResult<Conversation> {
    projects::repo::move_conversation(&*lock_db(state)?, conversation_id, project_id)
}

#[tauri::command]
pub fn project_list_assets(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<Vec<ProjectAssetBinding>> {
    project_list_assets_impl(&state, &project_id)
}

fn project_list_assets_impl(
    state: &AppState,
    project_id: &str,
) -> AppResult<Vec<ProjectAssetBinding>> {
    projects::repo::list_assets(&*lock_db(state)?, project_id)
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
    project_attach_asset_impl(
        &state,
        &project_id,
        &asset_id,
        display_name.as_deref(),
        selected_slice.as_ref(),
        selected_for_context.unwrap_or(false),
    )
}

fn project_attach_asset_impl(
    state: &AppState,
    project_id: &str,
    asset_id: &str,
    display_name: Option<&str>,
    selected_slice: Option<&AssetSliceSelector>,
    selected_for_context: bool,
) -> AppResult<ProjectAssetBinding> {
    projects::repo::attach_asset(
        &*lock_db(state)?,
        project_id,
        asset_id,
        display_name,
        selected_slice,
        selected_for_context,
    )
}

#[tauri::command]
pub fn project_detach_asset(
    state: State<'_, AppState>,
    project_id: String,
    asset_id: String,
) -> AppResult<u32> {
    project_detach_asset_impl(&state, &project_id, &asset_id)
}

fn project_detach_asset_impl(
    state: &AppState,
    project_id: &str,
    asset_id: &str,
) -> AppResult<u32> {
    projects::repo::detach_asset(&*lock_db(state)?, project_id, asset_id)
}

#[tauri::command]
pub fn project_set_asset_selected(
    state: State<'_, AppState>,
    project_id: String,
    asset_id: String,
    selected_for_context: bool,
    selected_slice: Option<AssetSliceSelector>,
) -> AppResult<ProjectAssetBinding> {
    project_set_asset_selected_impl(
        &state,
        &project_id,
        &asset_id,
        selected_for_context,
        selected_slice.as_ref(),
    )
}

fn project_set_asset_selected_impl(
    state: &AppState,
    project_id: &str,
    asset_id: &str,
    selected_for_context: bool,
    selected_slice: Option<&AssetSliceSelector>,
) -> AppResult<ProjectAssetBinding> {
    projects::repo::set_asset_selected(
        &*lock_db(state)?,
        project_id,
        asset_id,
        selected_for_context,
        selected_slice,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        ArtifactType, ErrorKind, InMemoryCredentialStore, StyleConfig,
    };
    use crate::repo;
    use rusqlite::params;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn temp_data_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-commands-project-{label}-{}",
            repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn state_with_dir(dir: &PathBuf) -> AppState {
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.data_dir = dir.clone();
        state
    }

    fn insert_asset(conn: &rusqlite::Connection, sha: &str, name: &str, confirmed: bool) -> String {
        let id = repo::new_id();
        let now = repo::now_ms();
        conn.execute(
            "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'csv', 'text/csv', 128, ?4, 'parsed', 0, ?5, ?6, ?6)",
            params![
                id,
                sha,
                name,
                format!("assets/{sha}.csv"),
                if confirmed { 1 } else { 0 },
                now
            ],
        )
        .unwrap();
        id
    }

    #[test]
    fn project_crud_archive_and_style_override_commands() {
        let dir = temp_data_dir("crud");
        let state = state_with_dir(&dir);

        let created = project_create_impl(
            &state,
            "季度复盘",
            Some("经营分析"),
            Some("先列结论"),
            Some("rocket"),
        )
        .unwrap();
        assert_eq!(created.name, "季度复盘");
        assert_eq!(created.description, "经营分析");
        assert_eq!(created.icon, "rocket");
        assert_eq!(created.current_instruction_revision, Some(1));

        let listed = project_list_impl(&state, None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].project.id, created.id);
        assert_eq!(listed[0].conversation_count, 0);

        let detail = project_get_impl(&state, &created.id).unwrap();
        assert_eq!(detail.project.id, created.id);
        assert_eq!(
            detail.current_instructions.as_ref().map(|r| r.content.as_str()),
            Some("先列结论")
        );

        let icon = project_update_icon_impl(&state, &created.id, "sparkles").unwrap();
        assert_eq!(icon.icon, "sparkles");
        let renamed = project_rename_impl(&state, &created.id, "改名后的项目").unwrap();
        assert_eq!(renamed.name, "改名后的项目");
        let described =
            project_update_description_impl(&state, &created.id, "更新后的描述").unwrap();
        assert_eq!(described.description, "更新后的描述");

        let archived = project_set_archived_impl(&state, &created.id, true).unwrap();
        assert!(archived.archived);
        assert!(project_list_impl(&state, Some(false)).unwrap().is_empty());
        assert_eq!(project_list_impl(&state, Some(true)).unwrap().len(), 1);
        let restored = project_set_archived_impl(&state, &created.id, false).unwrap();
        assert!(!restored.archived);

        let custom = ProjectStyleOverride::Custom {
            config: StyleConfig {
                extra_note: "结论先行".into(),
                ..Default::default()
            },
        };
        let overridden =
            project_update_style_override_impl(&state, &created.id, Some(&custom)).unwrap();
        assert_eq!(overridden.style_override, Some(custom));
        let cleared = project_update_style_override_impl(&state, &created.id, None).unwrap();
        assert_eq!(cleared.style_override, None);

        assert_eq!(
            project_create_impl(&state, "   ", None, None, None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            project_get_impl(&state, "missing-project").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            project_rename_impl(&state, "missing-project", "x")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            project_delete_impact_impl(&state, "missing-project")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_instruction_revisions_and_conversation_move_commands() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let project = project_create_impl(&state, "研究项目", None, Some("v1 rule"), None).unwrap();
        let revision2 =
            project_update_instructions_impl(&state, &project.id, "v2 rule").unwrap();
        assert_eq!(revision2.revision, 2);
        assert_eq!(revision2.content, "v2 rule");

        let revisions = project_list_instruction_revisions_impl(&state, &project.id).unwrap();
        assert_eq!(revisions.len(), 2);
        assert_eq!(revisions[0].revision, 2);
        assert_eq!(revisions[1].content, "v1 rule");

        let detail = project_get_impl(&state, &project.id).unwrap();
        assert_eq!(
            detail.current_instructions.as_ref().map(|r| r.revision),
            Some(2)
        );
        assert_eq!(detail.instruction_history.len(), 2);

        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "待移动会话").unwrap()
        };
        let moved = project_move_conversation_impl(&state, &conv.id, Some(&project.id)).unwrap();
        assert_eq!(moved.project_id.as_deref(), Some(project.id.as_str()));
        let detail = project_get_impl(&state, &project.id).unwrap();
        assert_eq!(detail.conversations.len(), 1);
        let unassigned = project_move_conversation_impl(&state, &conv.id, None).unwrap();
        assert_eq!(unassigned.project_id, None);

        assert_eq!(
            project_move_conversation_impl(&state, &conv.id, Some("missing-project"))
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            project_move_conversation_impl(&state, "missing-conversation", None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            project_update_instructions_impl(&state, "missing-project", "x")
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
    }

    #[test]
    fn project_asset_and_delete_commands() {
        let dir = temp_data_dir("assets");
        let state = state_with_dir(&dir);
        let project = project_create_impl(&state, "资料项目", None, None, None).unwrap();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "资料会话").unwrap()
        };
        let artifact = {
            let conn = state.db.lock().unwrap();
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                "报告",
                "# 不会被删除",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let (asset_id, unconfirmed_id) = {
            let conn = state.db.lock().unwrap();
            (
                insert_asset(&conn, "sha-project-confirmed", "revenue.csv", true),
                insert_asset(&conn, "sha-project-unconfirmed", "draft.csv", false),
            )
        };
        project_move_conversation_impl(&state, &conv.id, Some(&project.id)).unwrap();

        let slice = AssetSliceSelector {
            line_start: Some(2),
            line_end: Some(4),
            ..Default::default()
        };
        let binding = project_attach_asset_impl(
            &state,
            &project.id,
            &asset_id,
            Some("  收入明细  "),
            Some(&slice),
            true,
        )
        .unwrap();
        assert_eq!(binding.display_name, "收入明细");
        assert_eq!(binding.selected_slice, Some(slice.clone()));
        assert!(binding.selected_for_context);

        assert_eq!(
            project_attach_asset_impl(
                &state,
                &project.id,
                &unconfirmed_id,
                None,
                None,
                true
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            project_attach_asset_impl(&state, "missing-project", &asset_id, None, None, false)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            project_attach_asset_impl(&state, &project.id, "missing-asset", None, None, false)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let assets = project_list_assets_impl(&state, &project.id).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].asset.id, asset_id);

        let updated_slice = AssetSliceSelector {
            line_start: Some(1),
            line_end: Some(10),
            ..Default::default()
        };
        let toggled = project_set_asset_selected_impl(
            &state,
            &project.id,
            &asset_id,
            false,
            Some(&updated_slice),
        )
        .unwrap();
        assert!(!toggled.selected_for_context);
        assert_eq!(toggled.selected_slice, Some(updated_slice));
        assert_eq!(
            project_set_asset_selected_impl(&state, &project.id, "missing-asset", true, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        assert_eq!(
            project_detach_asset_impl(&state, &project.id, &asset_id).unwrap(),
            0
        );
        assert_eq!(
            project_detach_asset_impl(&state, &project.id, &asset_id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Re-attach so delete impact reports one bound asset.
        project_attach_asset_impl(&state, &project.id, &asset_id, None, None, false).unwrap();
        let impact = project_delete_impact_impl(&state, &project.id).unwrap();
        assert_eq!(impact.project_id, project.id);
        assert_eq!(impact.conversation_count, 1);
        assert_eq!(impact.artifact_count, 1);
        assert_eq!(impact.asset_count, 1);

        let deleted = project_delete_impl(&state, &project.id).unwrap();
        assert_eq!(deleted.deleted_project_id, project.id);
        assert_eq!(deleted.unassigned_conversations, 1);

        let detail = project_get_impl(&state, &project.id).unwrap_err();
        assert_eq!(detail.kind, ErrorKind::NotFound);
        assert_eq!(
            project_delete_impl(&state, &project.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
        let conv_after = {
            let conn = state.db.lock().unwrap();
            repo::conversation::get(&conn, &conv.id).unwrap()
        };
        assert_eq!(conv_after.project_id, None);
        let artifact_after = {
            let conn = state.db.lock().unwrap();
            repo::artifact::read(&conn, &dir, &artifact.id, None).unwrap()
        };
        assert_eq!(artifact_after.content, "# 不会被删除");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::repo;
    use rusqlite::params;
    use std::sync::Arc;
    use tauri::State;

    fn state_ref(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[test]
    fn all_project_command_wrappers_delegate_to_repository() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let created = project_create(
            state_ref(&state),
            "包装项目".into(),
            Some("描述".into()),
            Some("规则".into()),
            Some("rocket".into()),
        )
        .unwrap();
        let pid = created.id.clone();
        assert_eq!(project_list(state_ref(&state), None).unwrap().len(), 1);
        assert_eq!(project_list(state_ref(&state), Some(true)).unwrap().len(), 1);
        assert_eq!(project_get(state_ref(&state), pid.clone()).unwrap().project.id, pid);

        assert_eq!(
            project_update_icon(state_ref(&state), pid.clone(), "star".into())
                .unwrap()
                .icon,
            "star"
        );
        assert_eq!(
            project_rename(state_ref(&state), pid.clone(), "新名字".into())
                .unwrap()
                .name,
            "新名字"
        );
        assert_eq!(
            project_update_description(state_ref(&state), pid.clone(), "新描述".into())
                .unwrap()
                .description,
            "新描述"
        );
        assert!(project_set_archived(state_ref(&state), pid.clone(), true)
            .unwrap()
            .archived);
        assert!(!project_set_archived(state_ref(&state), pid.clone(), false)
            .unwrap()
            .archived);
        assert_eq!(
            project_update_style_override(state_ref(&state), pid.clone(), None)
                .unwrap()
                .style_override,
            None
        );
        assert!(project_update_instructions(
            state_ref(&state),
            pid.clone(),
            "v2".into(),
        )
        .unwrap()
        .revision
            == 2);
        assert_eq!(
            project_list_instruction_revisions(state_ref(&state), pid.clone())
                .unwrap()
                .len(),
            2
        );
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "c").unwrap()
        };
        assert_eq!(
            project_move_conversation(
                state_ref(&state),
                conv.id.clone(),
                Some(pid.clone()),
            )
            .unwrap()
            .project_id
            .as_deref(),
            Some(pid.as_str())
        );

        let asset_id = repo::new_id();
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
                 VALUES (?1, 'sha-project-cov', 'a.csv', 'csv', 'text/csv', 10, 'assets/a.csv', 'parsed', 0, 1, 1, 1)",
                params![asset_id],
            )
            .unwrap();
        }
        let binding = project_attach_asset(
            state_ref(&state),
            pid.clone(),
            asset_id.clone(),
            Some("资产".into()),
            None,
            Some(true),
        )
        .unwrap();
        assert!(binding.selected_for_context);
        assert_eq!(
            project_list_assets(state_ref(&state), pid.clone())
                .unwrap()
                .len(),
            1
        );
        assert!(
            project_set_asset_selected(
                state_ref(&state),
                pid.clone(),
                asset_id.clone(),
                false,
                None,
            )
            .unwrap()
            .selected_for_context
                == false
        );
        let _ = project_detach_asset(state_ref(&state), pid.clone(), asset_id).unwrap();

        assert_eq!(
            project_delete_impact(state_ref(&state), pid.clone())
                .unwrap()
                .conversation_count,
            1
        );
        let deleted = project_delete(state_ref(&state), pid.clone()).unwrap();
        assert_eq!(deleted.deleted_project_id, pid);
        assert!(project_list(state_ref(&state), None).unwrap().is_empty());
    }
}
