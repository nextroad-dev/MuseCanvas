//! Provider, credential and model commands. Keys go to `AppState::creds`, never SQLite,
//! and are never returned; `Provider::has_key` reports whether one is set.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, Model, NewProvider, Provider, ProviderPatch, RemoteModel};
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn provider_list(state: State<'_, AppState>) -> AppResult<Vec<Provider>> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn provider_create(state: State<'_, AppState>, input: NewProvider) -> AppResult<Provider> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn provider_update(state: State<'_, AppState>, id: String, patch: ProviderPatch) -> AppResult<Provider> {
    Err(AppError::not_implemented())
}

/// Also deletes the stored key.
#[tauri::command]
pub fn provider_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn provider_set_key(state: State<'_, AppState>, id: String, key: String) -> AppResult<Provider> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn provider_clear_key(state: State<'_, AppState>, id: String) -> AppResult<Provider> {
    Err(AppError::not_implemented())
}

/// Queries the provider's list-models endpoint (does not persist anything).
#[tauri::command]
pub async fn provider_fetch_models(state: State<'_, AppState>, id: String) -> AppResult<Vec<RemoteModel>> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn model_list(state: State<'_, AppState>, provider_id: String) -> AppResult<Vec<Model>> {
    Err(AppError::not_implemented())
}

/// `name` defaults to `remote_id`.
#[tauri::command]
pub fn model_add(
    state: State<'_, AppState>,
    provider_id: String,
    remote_id: String,
    name: Option<String>,
) -> AppResult<Model> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn model_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Err(AppError::not_implemented())
}
