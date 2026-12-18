//! Codex OAuth Tauri commands.

use crate::auth::codex::{self, CodexOAuthConfig};
use crate::contract::{AppError, AppResult, CodexAuthStart, CodexAuthStatus, Provider};
use crate::AppState;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;
use url::Url;

/// Validates that an external URL uses `http` or `https` and has a host.
pub fn validate_external_http_url(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("only http and https URLs are allowed"));
    }
    let parsed =
        Url::parse(trimmed).map_err(|_| AppError::invalid("only http and https URLs are allowed"))?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return Err(AppError::invalid("only http and https URLs are allowed"));
    }
    Ok(parsed.into())
}

#[tauri::command]
pub async fn open_external_url(app: AppHandle, url: String) -> AppResult<()> {
    let validated = validate_external_http_url(&url)?;
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
    let app_handle = app.clone();
    let url_for_main = validated.clone();

    app.run_on_main_thread(move || {
        let res = app_handle
            .opener()
            .open_url(&url_for_main, None::<&str>)
            .map_err(|e| e.to_string());
        let _ = tx.send(res);
    })
    .map_err(|e| AppError::internal(format!("无法调起系统浏览器：{e}")))?;

    let primary_err = match rx.await {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(e)) => e,
        Err(_) => "main thread opener channel closed".to_owned(),
    };

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let url_env = validated;
        let fallback = tokio::task::spawn_blocking(move || {
            std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    "Start-Process -FilePath $env:MC_OPEN_URL",
                ])
                .env("MC_OPEN_URL", &url_env)
                .creation_flags(CREATE_NO_WINDOW)
                .status()
        })
        .await;
        if let Ok(Ok(status)) = fallback {
            if status.success() {
                return Ok(());
            }
        }
    }

    Err(AppError::internal(format!("无法调起系统浏览器：{primary_err}")))
}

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

#[cfg(test)]
mod tests {
    use super::validate_external_http_url;
    use crate::contract::ErrorKind;

    #[test]
    fn validate_external_http_url_allows_http_and_https() {
        assert_eq!(
            validate_external_http_url("https://auth.openai.com/oauth/authorize?a=1&b=2").unwrap(),
            "https://auth.openai.com/oauth/authorize?a=1&b=2"
        );
        assert_eq!(
            validate_external_http_url("  http://localhost:1455/auth/callback  ").unwrap(),
            "http://localhost:1455/auth/callback"
        );
    }

    #[test]
    fn validate_external_http_url_rejects_non_http_and_invalid() {
        for bad in [
            "file:///C:/Windows/calc.exe",
            "javascript:alert(1)",
            "mailto:a@b.com",
            "",
            "   ",
            "not-a-url",
            "https://",
        ] {
            let err = validate_external_http_url(bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid, "expected Invalid for {bad:?}");
        }
    }
}
