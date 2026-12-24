//! Tauri commands for managing custom named style packs.

use super::conversation::lock_db;
use crate::contract::{
    AppResult, CustomStylePack, CustomStylePackInput, StylePackDeleteImpact, StylePackDeleteResult,
};
use crate::repo;
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn style_pack_list(state: State<'_, AppState>) -> AppResult<Vec<CustomStylePack>> {
    style_pack_list_impl(&state)
}

fn style_pack_list_impl(state: &AppState) -> AppResult<Vec<CustomStylePack>> {
    repo::style::list(&*lock_db(state)?)
}

#[tauri::command]
pub fn style_pack_create(
    state: State<'_, AppState>,
    input: CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    style_pack_create_impl(&state, &input)
}

fn style_pack_create_impl(
    state: &AppState,
    input: &CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    repo::style::create(&*lock_db(state)?, input)
}

#[tauri::command]
pub fn style_pack_update(
    state: State<'_, AppState>,
    id: String,
    input: CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    style_pack_update_impl(&state, &id, &input)
}

fn style_pack_update_impl(
    state: &AppState,
    id: &str,
    input: &CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    repo::style::update(&*lock_db(state)?, id, input)
}

#[tauri::command]
pub fn style_pack_delete_impact(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<StylePackDeleteImpact> {
    style_pack_delete_impact_impl(&state, &id)
}

fn style_pack_delete_impact_impl(
    state: &AppState,
    id: &str,
) -> AppResult<StylePackDeleteImpact> {
    repo::style::delete_impact(&*lock_db(state)?, id)
}

#[tauri::command]
pub fn style_pack_delete(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<StylePackDeleteResult> {
    style_pack_delete_impl(&state, &id)
}

fn style_pack_delete_impl(
    state: &AppState,
    id: &str,
) -> AppResult<StylePackDeleteResult> {
    repo::style::delete(&*lock_db(state)?, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, InMemoryCredentialStore, ProjectStyleOverride, StyleConfig};
    use crate::repo;
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        )
    }

    fn sample_input(name: &str) -> CustomStylePackInput {
        CustomStylePackInput {
            name: name.into(),
            description: "用于周报".into(),
            config: StyleConfig {
                direct_conclusion: true,
                extra_note: "按进展/阻塞/计划三段输出".into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn style_pack_commands_cover_crud_impact_and_delete() {
        let state = state();
        assert!(style_pack_list_impl(&state).unwrap().is_empty());

        let created = style_pack_create_impl(&state, &sample_input("周报汇报")).unwrap();
        assert_eq!(created.name, "周报汇报");
        assert_eq!(style_pack_list_impl(&state).unwrap(), vec![created.clone()]);

        assert_eq!(
            style_pack_create_impl(&state, &sample_input("周报汇报"))
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            style_pack_create_impl(
                &state,
                &CustomStylePackInput {
                    name: "空风格".into(),
                    description: String::new(),
                    config: StyleConfig::default(),
                },
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        let mut edited = sample_input("周报汇报-新版");
        edited.description = "新版描述".into();
        edited.config.extra_note = "结论先行".into();
        let updated = style_pack_update_impl(&state, &created.id, &edited).unwrap();
        assert_eq!(updated.name, "周报汇报-新版");
        assert_eq!(updated.description, "新版描述");
        assert_eq!(updated.config.extra_note, "结论先行");
        assert_eq!(
            style_pack_update_impl(&state, "missing-pack", &edited)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let project = {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "绑定项目", None, None).unwrap();
            crate::projects::repo::update_style_override(
                &conn,
                &project.id,
                Some(&ProjectStyleOverride::Pack {
                    pack_id: format!("custom:{}", created.id),
                    snapshot: StyleConfig::default(),
                }),
            )
            .unwrap()
        };

        let impact = style_pack_delete_impact_impl(&state, &created.id).unwrap();
        assert_eq!(impact.pack_id, created.id);
        assert!(!impact.used_by_global);
        assert_eq!(impact.project_names, vec!["绑定项目".to_owned()]);

        let deleted = style_pack_delete_impl(&state, &created.id).unwrap();
        assert_eq!(deleted.deleted_pack_id, created.id);
        assert!(!deleted.detached_global);
        assert_eq!(deleted.detached_project_count, 1);
        assert!(style_pack_list_impl(&state).unwrap().is_empty());
        assert_eq!(
            style_pack_delete_impl(&state, &created.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
        let project_after = {
            let conn = state.db.lock().unwrap();
            crate::projects::repo::get_project(&conn, &project.id).unwrap()
        };
        assert!(matches!(
            project_after.style_override,
            Some(ProjectStyleOverride::Custom { .. })
        ));
    }

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[test]
    fn style_pack_command_wrappers_cover_list_create_update_impact_delete() {
        let state = state();
        assert!(style_pack_list(command_state(&state)).unwrap().is_empty());

        let created = style_pack_create(command_state(&state), sample_input("命令风格")).unwrap();
        assert_eq!(created.name, "命令风格");
        assert_eq!(
            style_pack_list(command_state(&state)).unwrap(),
            vec![created.clone()]
        );

        let updated = style_pack_update(
            command_state(&state),
            created.id.clone(),
            sample_input("命令风格-更新"),
        )
        .unwrap();
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.name, "命令风格-更新");

        let impact = style_pack_delete_impact(command_state(&state), created.id.clone()).unwrap();
        assert_eq!(impact.pack_id, created.id);

        let deleted = style_pack_delete(command_state(&state), created.id.clone()).unwrap();
        assert_eq!(deleted.deleted_pack_id, created.id);
        assert!(style_pack_list(command_state(&state)).unwrap().is_empty());
    }
}
