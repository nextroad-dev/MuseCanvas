//! Codex OAuth Tauri commands (Phase 0 stubs; implemented in Phase 1).

use crate::contract::{AppError, AppResult, CodexAuthStart, CodexAuthStatus, Provider};
use crate::AppState;
use tauri::{AppHandle, State};

#[tauri::command]
pub async fn codex_login_start(
    _app: AppHandle,
    _state: State<'_, AppState>,
    _provider_id: Option<String>,
) -> AppResult<CodexAuthStart> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn codex_login_status(
    _state: State<'_, AppState>,
    _login_id: String,
) -> AppResult<CodexAuthStatus> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub async fn codex_login_complete_url(
    _state: State<'_, AppState>,
    _login_id: String,
    _callback_url: String,
) -> AppResult<Provider> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn codex_login_cancel(_state: State<'_, AppState>, _login_id: String) -> AppResult<()> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub async fn codex_logout(
    _state: State<'_, AppState>,
    _provider_id: String,
) -> AppResult<Provider> {
    Err(AppError::not_implemented())
}
