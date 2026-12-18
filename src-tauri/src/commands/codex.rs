//! Codex OAuth Tauri commands.

use crate::auth::codex::{self, CodexOAuthConfig};
use crate::contract::{AppResult, CodexAuthStart, CodexAuthStatus, Provider};
use crate::AppState;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub async fn codex_login_start(
    app: AppHandle,
    state: State<'_, AppState>,
    provider_id: Option<String>,
) -> AppResult<CodexAuthStart> {
    let (started, listener, cancel) =
        codex::start_login(&state, CodexOAuthConfig::default(), provider_id).await?;
    if let Some(listener) = listener {
        let app_handle = app.clone();
        let login_id = started.login_id.clone();
        tauri::async_runtime::spawn(async move {
            let state = app_handle.state::<AppState>();
            codex::run_loopback_listener(listener, &state, login_id, cancel).await;
        });
    }
    let _ = app.opener().open_url(&started.auth_url, None::<&str>);
    Ok(started)
}

#[tauri::command]
pub fn codex_login_status(
    state: State<'_, AppState>,
    login_id: String,
) -> AppResult<CodexAuthStatus> {
    codex::login_status(&state, &login_id)
}

#[tauri::command]
pub async fn codex_login_complete_url(
    state: State<'_, AppState>,
    login_id: String,
    callback_url: String,
) -> AppResult<Provider> {
    codex::complete_login_url(&state, &login_id, &callback_url).await
}

#[tauri::command]
pub fn codex_login_cancel(state: State<'_, AppState>, login_id: String) -> AppResult<()> {
    codex::cancel_login(&state, &login_id)
}

#[tauri::command]
pub async fn codex_logout(
    state: State<'_, AppState>,
    provider_id: String,
) -> AppResult<Provider> {
    codex::logout(&state, &provider_id)
}
