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
    let parsed = Url::parse(trimmed)
        .map_err(|_| AppError::invalid("only http and https URLs are allowed"))?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return Err(AppError::invalid("only http and https URLs are allowed"));
    }
    Ok(parsed.into())
}

/// Parses the executable path from a Windows `shell\open\command` registry string.
pub fn parse_windows_open_command(cmd: &str) -> Option<String> {
    let s = cmd.trim_start();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim();
        return (!exe.is_empty()).then(|| exe.to_owned());
    }
    let exe = s.split_whitespace().next().unwrap_or("").trim();
    (!exe.is_empty()).then(|| exe.to_owned())
}

#[cfg(windows)]
mod win_browser {
    use super::parse_windows_open_command;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Path;

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as usize as isize;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as usize as isize;
    const RRF_RT_REG_SZ_OR_EXPAND: u32 = 0x0000_0006;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            sub_key: *const u16,
            value: *const u16,
            flags: u32,
            value_type: *mut u32,
            data: *mut core::ffi::c_void,
            data_size: *mut u32,
        ) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsString::from(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn read_reg_string(root: isize, subkey: &str, value_name: Option<&str>) -> Option<String> {
        let key_w = to_wide(subkey);
        let val_w = value_name.map(to_wide);
        let val_ptr = val_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut bytes: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                root,
                key_w.as_ptr(),
                val_ptr,
                RRF_RT_REG_SZ_OR_EXPAND,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if status != 0 || bytes < 2 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize) / 2];
        let status = unsafe {
            RegGetValueW(
                root,
                key_w.as_ptr(),
                val_ptr,
                RRF_RT_REG_SZ_OR_EXPAND,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != 0 {
            return None;
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        let s = OsString::from_wide(&buf).to_string_lossy().into_owned();
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    fn resolve_prog_id_exe(prog_id: &str) -> Option<String> {
        let hkcu_key = format!(r"Software\Classes\{prog_id}\shell\open\command");
        let hklm_key = format!(r"SOFTWARE\Classes\{prog_id}\shell\open\command");
        let cmd = read_reg_string(HKEY_CURRENT_USER, &hkcu_key, None)
            .or_else(|| read_reg_string(HKEY_LOCAL_MACHINE, &hklm_key, None))?;
        let exe = parse_windows_open_command(&cmd)?;
        Path::new(&exe).is_file().then_some(exe)
    }

    pub fn resolve_windows_browser_exe() -> Option<String> {
        let prog_id = read_reg_string(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoiceLatest\ProgId",
            Some("ProgId"),
        )
        .or_else(|| {
            read_reg_string(
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
                Some("ProgId"),
            )
        });

        if let Some(pid) = prog_id {
            if let Some(exe) = resolve_prog_id_exe(&pid) {
                return Some(exe);
            }
        }

        for browser in ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe"] {
            let subkey = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{browser}");
            if let Some(exe) = read_reg_string(HKEY_CURRENT_USER, &subkey, None)
                .or_else(|| read_reg_string(HKEY_LOCAL_MACHINE, &subkey, None))
            {
                if Path::new(&exe).is_file() {
                    return Some(exe);
                }
            }
        }

        None
    }
}

#[tauri::command]
pub async fn open_external_url(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
) -> AppResult<()> {
    let validated = validate_external_http_url(&url)?;
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        crate::runtime::ensure_outbound_allowed(&conn, &validated, "external_browser", None, None)?;
    }

    #[cfg(windows)]
    {
        if let Some(exe) = win_browser::resolve_windows_browser_exe() {
            if std::process::Command::new(&exe)
                .arg(&validated)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
    }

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

    Err(AppError::internal(format!(
        "无法调起系统浏览器：{primary_err}"
    )))
}

#[tauri::command]
pub async fn codex_login_start(
    app: AppHandle,
    state: State<'_, AppState>,
    provider_id: Option<String>,
) -> AppResult<CodexAuthStart> {
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        crate::runtime::ensure_outbound_allowed(&conn, "auth.openai.com", "oauth", None, None)?;
    }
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
pub async fn codex_logout(state: State<'_, AppState>, provider_id: String) -> AppResult<Provider> {
    codex::logout(&state, &provider_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        AuthMode, CodexAuthState, ErrorKind, InMemoryCredentialStore, NewProvider, Protocol,
    };
    use crate::repo;
    use crate::AppState;
    use std::sync::Arc;

    fn state_arg(state: &AppState) -> tauri::State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<tauri::State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-reference wrapper around a managed value;
        // tests construct it directly instead of booting a full Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, tauri::State<'_, AppState>>(state) }
    }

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

    #[test]
    fn parse_windows_open_command_handles_quoted_and_unquoted() {
        assert_eq!(
            super::parse_windows_open_command(
                r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --js-flags="--max-old-space-size=8192" --single-argument %1"#
            ).as_deref(),
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        );
        assert_eq!(
            super::parse_windows_open_command(r"C:\Apps\browser.exe %1").as_deref(),
            Some(r"C:\Apps\browser.exe")
        );
        assert_eq!(super::parse_windows_open_command("   "), None);
        assert_eq!(super::parse_windows_open_command(r#""""#), None);
    }

    #[cfg(windows)]
    #[test]
    fn resolve_windows_browser_exe_does_not_panic() {
        if let Some(exe) = super::win_browser::resolve_windows_browser_exe() {
            assert!(
                std::path::Path::new(&exe).is_file(),
                "resolved browser path must exist: {exe}"
            );
        }
    }

    #[test]
    fn login_status_and_cancel_commands_delegate_and_propagate_errors() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        assert_eq!(
            codex_login_status(state_arg(&state), "missing".into())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            codex_login_cancel(state_arg(&state), "missing".into())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let token = tokio_util::sync::CancellationToken::new();
        let pending = crate::auth::codex::PendingLogin {
            login_id: "login-1".into(),
            provider_id: None,
            state_param: "state-1".into(),
            code_verifier: "verifier-1".into(),
            redirect_uri: "http://localhost:1455/auth/callback".into(),
            status: CodexAuthState::Pending,
            provider: None,
            error: Some(AppError::new(ErrorKind::Auth, "pending detail")),
            cancel: token.clone(),
            config: CodexOAuthConfig::default(),
        };
        state
            .codex_logins
            .lock()
            .unwrap()
            .insert("login-1".into(), pending);
        let exchange = tokio_util::sync::CancellationToken::new();
        let models = tokio_util::sync::CancellationToken::new();
        let unrelated = tokio_util::sync::CancellationToken::new();
        {
            let mut map = state.inflight.lock().unwrap();
            map.insert("codex-login:login-1:exchange".into(), exchange.clone());
            map.insert("codex-models:login-1:list".into(), models.clone());
            map.insert("other:key".into(), unrelated.clone());
        }

        let status = codex_login_status(state_arg(&state), "login-1".into()).unwrap();
        assert_eq!(status.state, CodexAuthState::Pending);
        assert_eq!(status.error.unwrap().message, "pending detail");

        codex_login_cancel(state_arg(&state), "login-1".into()).unwrap();
        assert!(token.is_cancelled());
        assert!(exchange.is_cancelled());
        assert!(models.is_cancelled());
        assert!(!unrelated.is_cancelled());
        let status = codex_login_status(state_arg(&state), "login-1".into()).unwrap();
        assert_eq!(status.state, CodexAuthState::Cancelled);
    }

    #[tokio::test]
    async fn complete_url_and_logout_commands_delegate() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let err = codex_login_complete_url(
            state_arg(&state),
            "missing-login".into(),
            "http://localhost:1455/auth/callback?code=x&state=y".into(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        let provider = {
            let conn = state.db.lock().unwrap();
            repo::provider::create(
                &conn,
                &NewProvider {
                    name: "ChatGPT Codex".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: "https://chatgpt.com/backend-api/codex".into(),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap()
        };
        state
            .creds
            .set(&codex::codex_access_key(&provider.id), "access-token")
            .unwrap();
        state
            .creds
            .set(&codex::codex_refresh_key(&provider.id), "refresh-token")
            .unwrap();

        let logged_out = codex_logout(state_arg(&state), provider.id.clone())
            .await
            .unwrap();
        assert_eq!(logged_out.id, provider.id);
        assert!(!logged_out.has_key);
        assert_eq!(logged_out.account_meta, None);
        assert_eq!(
            state
                .creds
                .get(&codex::codex_access_key(&provider.id))
                .unwrap(),
            None
        );
        assert_eq!(
            state
                .creds
                .get(&codex::codex_refresh_key(&provider.id))
                .unwrap(),
            None
        );

        let err = codex_logout(state_arg(&state), "missing-provider".into())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);
    }
}
