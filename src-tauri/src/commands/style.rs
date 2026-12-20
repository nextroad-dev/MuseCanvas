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
    repo::style::list(&*lock_db(&state)?)
}

#[tauri::command]
pub fn style_pack_create(
    state: State<'_, AppState>,
    input: CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    repo::style::create(&*lock_db(&state)?, &input)
}

#[tauri::command]
pub fn style_pack_update(
    state: State<'_, AppState>,
    id: String,
    input: CustomStylePackInput,
) -> AppResult<CustomStylePack> {
    repo::style::update(&*lock_db(&state)?, &id, &input)
}

#[tauri::command]
pub fn style_pack_delete_impact(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<StylePackDeleteImpact> {
    repo::style::delete_impact(&*lock_db(&state)?, &id)
}

#[tauri::command]
pub fn style_pack_delete(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<StylePackDeleteResult> {
    repo::style::delete(&*lock_db(&state)?, &id)
}
