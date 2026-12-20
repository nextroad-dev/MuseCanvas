//! Assistant profile commands. Stored prompts and configuration remain local.

use super::conversation::lock_db;
use crate::contract::{Agent, AgentInput, AppResult};
use crate::repo;
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn agent_list(state: State<'_, AppState>) -> AppResult<Vec<Agent>> {
    list(&state)
}

fn list(state: &AppState) -> AppResult<Vec<Agent>> {
    repo::agent::list(&*lock_db(state)?)
}

#[tauri::command]
pub fn agent_create(state: State<'_, AppState>, input: AgentInput) -> AppResult<Agent> {
    create(&state, &input)
}

fn create(state: &AppState, input: &AgentInput) -> AppResult<Agent> {
    repo::agent::create(&*lock_db(state)?, input)
}

#[tauri::command]
pub fn agent_update(state: State<'_, AppState>, id: String, input: AgentInput) -> AppResult<Agent> {
    update(&state, &id, &input)
}

fn update(state: &AppState, id: &str, input: &AgentInput) -> AppResult<Agent> {
    repo::agent::update(&*lock_db(state)?, id, input)
}

#[tauri::command]
pub fn agent_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    delete(&state, &id)
}

fn delete(state: &AppState, id: &str) -> AppResult<()> {
    repo::agent::delete(&*lock_db(state)?, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AgentConfig, ErrorKind, InMemoryCredentialStore};
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()))
    }

    fn input() -> AgentInput {
        AgentInput {
            name: "Editor".into(),
            system_prompt: "Be clear.".into(),
            model_id: None,
            config: AgentConfig::default(),
        }
    }

    #[test]
    fn commands_create_list_update_and_delete() {
        let state = state();
        let created = create(&state, &input()).unwrap();
        assert_eq!(list(&state).unwrap(), vec![created.clone()]);

        let updated = update(
            &state,
            &created.id,
            &AgentInput {
                name: "Writer".into(),
                system_prompt: "Use short sentences.".into(),
                ..input()
            },
        )
        .unwrap();
        assert_eq!(updated.name, "Writer");
        assert_eq!(updated.system_prompt, "Use short sentences.");

        delete(&state, &created.id).unwrap();
        assert!(list(&state).unwrap().is_empty());
        assert_eq!(
            delete(&state, &created.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
    }
}
