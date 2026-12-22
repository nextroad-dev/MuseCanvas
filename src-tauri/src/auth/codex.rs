//! ChatGPT / Codex OAuth 2.0 PKCE engine and token lifecycle management.

use crate::contract::{
    AccountMeta, AppError, AppResult, AuthMode, CodexAuthStart, CodexAuthState, CodexAuthStatus,
    ErrorKind, NewProvider, Protocol, Provider,
};
use crate::provider::openai_responses::CODEX_DEFAULT_MODELS;
use crate::{repo, AppState};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use url::Url;

const CODEX_PRESET_ID: &str = "openai-codex";
const CODEX_DEFAULT_NAME: &str = "ChatGPT Codex";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const REFRESH_LEEWAY_MS: i64 = 60_000;

/// Credential store key for a Codex provider's OAuth access token.
pub fn codex_access_key(provider_id: &str) -> String {
    format!("codex:{provider_id}:access")
}

/// Credential store key for a Codex provider's OAuth refresh token.
pub fn codex_refresh_key(provider_id: &str) -> String {
    format!("codex:{provider_id}:refresh")
}

/// Endpoints and client configuration for Codex OAuth PKCE.
/// Parameterized so unit tests can point at a local `axum` mock server.
#[derive(Debug, Clone)]
pub struct CodexOAuthConfig {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub codex_base_url: String,
}

impl Default for CodexOAuthConfig {
    fn default() -> Self {
        Self {
            authorize_url: "https://auth.openai.com/oauth/authorize".to_owned(),
            token_url: "https://auth.openai.com/oauth/token".to_owned(),
            client_id: "app_EMoamEEZ73f0CkXaXp7hrann".to_owned(),
            redirect_uri: "http://localhost:1455/auth/callback".to_owned(),
            codex_base_url: "https://chatgpt.com/backend-api/codex".to_owned(),
        }
    }
}

/// State for an in-flight Codex OAuth login attempt.
#[derive(Debug, Clone)]
pub struct PendingLogin {
    pub login_id: String,
    pub provider_id: Option<String>,
    pub state_param: String,
    pub code_verifier: String,
    pub redirect_uri: String,
    pub status: CodexAuthState,
    pub provider: Option<Provider>,
    pub error: Option<AppError>,
    pub cancel: CancellationToken,
    pub config: CodexOAuthConfig,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

/// Generates a 32-byte random PKCE `code_verifier` (base64url without padding).
pub fn generate_pkce_verifier() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Computes the S256 `code_challenge` for a `code_verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn generate_state() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Builds the OpenAI OAuth authorize URL with PKCE parameters.
pub fn build_authorize_url(
    cfg: &CodexOAuthConfig,
    code_challenge: &str,
    state: &str,
) -> AppResult<String> {
    let mut url = Url::parse(&cfg.authorize_url)
        .map_err(|e| AppError::invalid(format!("invalid authorize URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", &cfg.redirect_uri)
        .append_pair("scope", "openid profile email offline_access")
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state)
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("originator", "codex_cli_rs");
    Ok(url.into())
}

/// Decodes the payload of a JWT without signature verification (display claims only).
pub fn decode_jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let trimmed = payload.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD.decode(trimmed).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Extracts display metadata (`email`, `plan_type`, `account_id`, `expires_at`) from JWT claims.
pub fn extract_account_meta(
    access_token: Option<&str>,
    id_token: Option<&str>,
    expires_in: Option<i64>,
    now_ms: i64,
) -> AccountMeta {
    let id_claims = id_token.and_then(decode_jwt_claims);
    let access_claims = access_token.and_then(decode_jwt_claims);

    let pick_str = |key: &str| -> Option<String> {
        id_claims
            .as_ref()
            .and_then(|c| c.get(key))
            .and_then(Value::as_str)
            .or_else(|| {
                access_claims
                    .as_ref()
                    .and_then(|c| c.get(key))
                    .and_then(Value::as_str)
            })
            .map(str::to_owned)
    };

    let pick_auth_str = |key: &str| -> Option<String> {
        id_claims
            .as_ref()
            .and_then(|c| c.get("https://api.openai.com/auth"))
            .and_then(|a| a.get(key))
            .and_then(Value::as_str)
            .or_else(|| {
                access_claims
                    .as_ref()
                    .and_then(|c| c.get("https://api.openai.com/auth"))
                    .and_then(|a| a.get(key))
                    .and_then(Value::as_str)
            })
            .map(str::to_owned)
    };

    AccountMeta {
        email: pick_str("email"),
        plan_type: pick_auth_str("chatgpt_plan_type"),
        account_id: pick_auth_str("chatgpt_account_id"),
        expires_at: expires_in.map(|sec| now_ms + sec.saturating_mul(1000)),
    }
}

fn oauth_http_error(status: u16, body: &str) -> AppError {
    let kind = match status {
        400 | 401 | 403 => ErrorKind::Auth,
        429 => ErrorKind::RateLimit,
        _ => ErrorKind::Provider,
    };
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error_description")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.trim().chars().take(200).collect());
    let msg = if detail.is_empty() {
        format!("OAuth HTTP {status}")
    } else {
        format!("OAuth HTTP {status}: {detail}")
    };
    AppError::new(kind, msg)
}

async fn post_token_form(
    http: &reqwest::Client,
    token_url: &str,
    params: &[(&str, &str)],
) -> AppResult<TokenResponse> {
    let encoded: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    let resp = http
        .post(token_url)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(encoded)
        .send()
        .await
        .map_err(|e| AppError::new(ErrorKind::Network, format!("OAuth request failed: {e}")))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| {
        AppError::new(
            ErrorKind::Network,
            format!("OAuth response read failed: {e}"),
        )
    })?;
    if !status.is_success() {
        return Err(oauth_http_error(status.as_u16(), &text));
    }
    serde_json::from_str(&text).map_err(|e| {
        AppError::new(
            ErrorKind::Provider,
            format!("invalid OAuth token JSON: {e}"),
        )
    })
}

fn lock_db(state: &AppState) -> AppResult<std::sync::MutexGuard<'_, rusqlite::Connection>> {
    state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))
}

fn persist_codex_login(
    state: &AppState,
    cfg: &CodexOAuthConfig,
    target_provider_id: Option<&str>,
    tokens: TokenResponse,
) -> AppResult<Provider> {
    let meta = extract_account_meta(
        Some(&tokens.access_token),
        tokens.id_token.as_deref(),
        tokens.expires_in,
        repo::now_ms(),
    );

    let (rec, created_new) = {
        let conn = lock_db(state)?;
        let existing = match target_provider_id {
            Some(pid) => Some(repo::provider::get(&conn, pid)?),
            None => repo::provider::find_by_preset(&conn, CODEX_PRESET_ID)?,
        };
        match existing {
            Some(r) => (r, false),
            None => (
                repo::provider::create(
                    &conn,
                    &NewProvider {
                        name: CODEX_DEFAULT_NAME.to_owned(),
                        protocol: Protocol::OpenAiResponses,
                        base_url: cfg.codex_base_url.clone(),
                        preset_id: Some(CODEX_PRESET_ID.to_owned()),
                        api_key: None,
                        auth_mode: Some(AuthMode::CodexOAuth),
                    },
                )?,
                true,
            ),
        }
    };

    if let Err(e) = state
        .creds
        .set(&codex_access_key(&rec.id), &tokens.access_token)
    {
        if created_new {
            let _ = state.creds.delete(&codex_access_key(&rec.id));
            if let Ok(conn) = lock_db(state) {
                let _ = repo::provider::delete(&conn, &rec.id);
            }
        }
        return Err(e);
    }
    if let Some(rt) = tokens
        .refresh_token
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        if let Err(e) = state.creds.set(&codex_refresh_key(&rec.id), rt) {
            if created_new {
                let _ = state.creds.delete(&codex_access_key(&rec.id));
                let _ = state.creds.delete(&codex_refresh_key(&rec.id));
                if let Ok(conn) = lock_db(state) {
                    let _ = repo::provider::delete(&conn, &rec.id);
                }
            }
            return Err(e);
        }
    }

    let prev_account_id = rec
        .account_meta
        .as_ref()
        .and_then(|m| m.account_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let new_account_id = meta
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let updated = {
        let conn = lock_db(state)?;
        let updated = repo::provider::set_account_meta(&conn, &rec.id, Some(&meta))?;
        if repo::model::list_for_provider(&conn, &updated.id)?.is_empty() {
            for &model_id in CODEX_DEFAULT_MODELS {
                repo::model::add(&conn, &updated.id, model_id, model_id)?;
            }
        }
        updated
    };

    if !created_new && (prev_account_id != new_account_id || new_account_id.is_none()) {
        if new_account_id.is_none() {
            state.model_meta_cache.clear_provider(&updated.id);
        }
    }

    Ok(updated.into_provider(true))
}

fn parse_callback_query(
    callback_url: &str,
) -> AppResult<(Option<String>, Option<String>, Option<String>)> {
    let url = Url::parse(callback_url)
        .map_err(|e| AppError::invalid(format!("invalid callback URL: {e}")))?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut error_desc = None;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => error_desc = Some(v.into_owned()),
            _ => {}
        }
    }
    if let Some(err) = error {
        let msg = match error_desc {
            Some(d) if !d.is_empty() => format!("OAuth error: {err}: {d}"),
            _ => format!("OAuth error: {err}"),
        };
        return Err(AppError::new(ErrorKind::Auth, msg));
    }
    Ok((code, state, error_desc))
}

async fn finish_login_from_url(
    state: &AppState,
    login_id: &str,
    callback_url: &str,
) -> AppResult<Provider> {
    let (pending_provider_id, expected_state, code_verifier, cfg, cancel) = {
        let logins = state
            .codex_logins
            .lock()
            .map_err(|_| AppError::internal("codex_logins lock poisoned"))?;
        let pending = logins
            .get(login_id)
            .ok_or_else(|| AppError::not_found("login session not found"))?;
        if pending.status == CodexAuthState::Cancelled {
            return Err(AppError::invalid("login was cancelled"));
        }
        if let Some(ref provider) = pending.provider {
            return Ok(provider.clone());
        }
        (
            pending.provider_id.clone(),
            pending.state_param.clone(),
            pending.code_verifier.clone(),
            pending.config.clone(),
            pending.cancel.clone(),
        )
    };

    let (code, got_state, _) = match parse_callback_query(callback_url) {
        Ok(v) => v,
        Err(e) => {
            mark_login_failed(state, login_id, e.clone());
            return Err(e);
        }
    };

    if got_state.as_deref() != Some(expected_state.as_str()) {
        let err = AppError::new(ErrorKind::Auth, "OAuth state mismatch");
        mark_login_failed(state, login_id, err.clone());
        return Err(err);
    }

    let code = match code.filter(|c| !c.trim().is_empty()) {
        Some(c) => c,
        None => {
            let err = AppError::invalid("callback URL is missing authorization code");
            mark_login_failed(state, login_id, err.clone());
            return Err(err);
        }
    };

    cancel.cancel();

    let tokens = match post_token_form(
        &state.http,
        &cfg.token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &cfg.redirect_uri),
            ("client_id", &cfg.client_id),
            ("code_verifier", &code_verifier),
        ],
    )
    .await
    {
        Ok(t) => t,
        Err(e) => {
            mark_login_failed(state, login_id, e.clone());
            return Err(e);
        }
    };

    let had_models_before = {
        let conn = lock_db(state)?;
        let existing_id = match pending_provider_id.as_deref() {
            Some(pid) => Some(pid.to_owned()),
            None => repo::provider::find_by_preset(&conn, CODEX_PRESET_ID)?.map(|r| r.id),
        };
        match existing_id {
            Some(pid) => !repo::model::list_for_provider(&conn, &pid)?.is_empty(),
            None => false,
        }
    };

    let access_for_sync = tokens.access_token.clone();
    let provider = match persist_codex_login(state, &cfg, pending_provider_id.as_deref(), tokens) {
        Ok(p) => p,
        Err(e) => {
            mark_login_failed(state, login_id, e.clone());
            return Err(e);
        }
    };

    let mut synced_remote = false;
    if !had_models_before {
        let adapter_cfg = crate::provider::ProviderConfig {
            protocol: provider.protocol,
            base_url: provider.base_url.clone(),
            api_key: access_for_sync,
            auth_mode: AuthMode::CodexOAuth,
            account_id: provider
                .account_meta
                .as_ref()
                .and_then(|m| m.account_id.clone()),
        };
        if let Ok(adapter) = crate::provider::adapter_for(adapter_cfg, state.http.clone()) {
            if let Ok(Ok(remote_models)) =
                tokio::time::timeout(Duration::from_secs(8), adapter.list_models()).await
            {
                if !remote_models.is_empty() {
                    if let Ok(conn) = lock_db(state) {
                        if let Ok(rec) = repo::provider::get(&conn, &provider.id) {
                            let _ = crate::provider::capabilities::store_remote_metadata(
                                &conn,
                                &state.model_meta_cache,
                                &rec,
                                &remote_models,
                                repo::now_ms(),
                            );
                        }
                        if let Ok(existing) = repo::model::list_for_provider(&conn, &provider.id) {
                            for m in existing {
                                let _ = repo::model::delete(&conn, &m.id);
                            }
                            for rm in remote_models {
                                let _ =
                                    repo::model::add(&conn, &provider.id, &rm.remote_id, &rm.name);
                            }
                        }
                        synced_remote = true;
                    }
                }
            }
        }
        if !synced_remote {
            if let Ok(conn) = lock_db(state) {
                if let Ok(rec) = repo::provider::get(&conn, &provider.id) {
                    let _ = crate::provider::capabilities::record_preset_sync(
                        &conn,
                        &rec,
                        repo::now_ms(),
                        None,
                    );
                }
            }
        }
    }

    if let Ok(mut logins) = state.codex_logins.lock() {
        if let Some(pending) = logins.get_mut(login_id) {
            pending.status = CodexAuthState::Succeeded;
            pending.provider = Some(provider.clone());
            pending.error = None;
        }
    }

    Ok(provider)
}

fn mark_login_failed(state: &AppState, login_id: &str, err: AppError) {
    if let Ok(mut logins) = state.codex_logins.lock() {
        if let Some(pending) = logins.get_mut(login_id) {
            if pending.status == CodexAuthState::Pending {
                pending.status = CodexAuthState::Failed;
                pending.error = Some(err);
            }
        }
    }
}

fn loopback_port(redirect_uri: &str) -> u16 {
    Url::parse(redirect_uri)
        .ok()
        .and_then(|u| u.port())
        .unwrap_or(1455)
}

async fn write_html_response(stream: &mut tokio::net::TcpStream, status: &str, body_html: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_html}",
        body_html.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Starts a Codex OAuth PKCE login flow (without launching a browser).
/// Attempts to bind the local callback listener; if port 1455 is busy, still
/// stores the pending login so `complete_login_url` can finish the flow.
/// Returns `(CodexAuthStart, Option<TcpListener>)` so the caller can spawn
/// [`run_loopback_listener`] on the appropriate runtime.
pub async fn start_login(
    state: &AppState,
    cfg: CodexOAuthConfig,
    provider_id: Option<String>,
) -> AppResult<(CodexAuthStart, Option<TcpListener>, CancellationToken)> {
    let code_verifier = generate_pkce_verifier();
    let code_challenge = pkce_challenge(&code_verifier);
    let state_param = generate_state();
    let login_id = repo::new_id();
    let cancel = CancellationToken::new();

    let port = loopback_port(&cfg.redirect_uri);
    let listener = TcpListener::bind(("127.0.0.1", port)).await.ok();

    let mut effective_cfg = cfg;
    if let Some(ref l) = listener {
        if port == 0 {
            if let Ok(addr) = l.local_addr() {
                if let Ok(mut u) = Url::parse(&effective_cfg.redirect_uri) {
                    let _ = u.set_port(Some(addr.port()));
                    effective_cfg.redirect_uri = u.into();
                }
            }
        }
    }

    let auth_url = build_authorize_url(&effective_cfg, &code_challenge, &state_param)?;
    let redirect_uri = effective_cfg.redirect_uri.clone();

    let pending = PendingLogin {
        login_id: login_id.clone(),
        provider_id,
        state_param,
        code_verifier,
        redirect_uri: redirect_uri.clone(),
        status: CodexAuthState::Pending,
        provider: None,
        error: None,
        cancel: cancel.clone(),
        config: effective_cfg,
    };

    {
        let mut logins = state
            .codex_logins
            .lock()
            .map_err(|_| AppError::internal("codex_logins lock poisoned"))?;
        logins.insert(login_id.clone(), pending);
    }

    Ok((
        CodexAuthStart {
            login_id,
            auth_url,
            redirect_uri,
        },
        listener,
        cancel,
    ))
}

pub async fn run_loopback_listener(
    listener: TcpListener,
    state: &AppState,
    login_id: String,
    cancel: CancellationToken,
) {
    let deadline = tokio::time::sleep(LOGIN_TIMEOUT);
    tokio::pin!(deadline);

    loop {
        let mut stream = tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            _ = &mut deadline => {
                mark_login_failed(state, &login_id, AppError::new(ErrorKind::Auth, "OAuth login timed out"));
                return;
            }
            accepted = listener.accept() => match accepted {
                Ok((s, _)) => s,
                Err(_) => return,
            }
        };

        let mut buf = [0u8; 8192];
        let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => continue,
        };
        let req_text = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_text.lines().next().unwrap_or("");
        let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("/");
        if !path_and_query.starts_with("/auth/callback") {
            write_html_response(
                &mut stream,
                "404 Not Found",
                "<html><body>Not Found</body></html>",
            )
            .await;
            continue;
        }

        let full_url = format!("http://localhost{path_and_query}");
        match finish_login_from_url(state, &login_id, &full_url).await {
            Ok(_) => {
                write_html_response(
                    &mut stream,
                    "200 OK",
                    "<!doctype html><html><meta charset=\"utf-8\"><body><p>MuseCanvas 登录成功，可关闭此页面。</p></body></html>",
                )
                .await;
                return;
            }
            Err(e) => {
                let html = format!(
                    "<!doctype html><html><meta charset=\"utf-8\"><body><p>登录失败：{}</p></body></html>",
                    e.message
                );
                write_html_response(&mut stream, "400 Bad Request", &html).await;
                return;
            }
        }
    }
}

/// Returns the current status of an in-flight or completed Codex login.
pub fn login_status(state: &AppState, login_id: &str) -> AppResult<CodexAuthStatus> {
    let logins = state
        .codex_logins
        .lock()
        .map_err(|_| AppError::internal("codex_logins lock poisoned"))?;
    let pending = logins
        .get(login_id)
        .ok_or_else(|| AppError::not_found("login session not found"))?;
    Ok(CodexAuthStatus {
        state: pending.status,
        provider: pending.provider.clone(),
        error: pending.error.clone(),
    })
}

/// Completes a pending login from a manually pasted callback URL.
pub async fn complete_login_url(
    state: &AppState,
    login_id: &str,
    callback_url: &str,
) -> AppResult<Provider> {
    finish_login_from_url(state, login_id, callback_url).await
}

/// Cancels a pending login session and stops its loopback listener.
pub fn cancel_login(state: &AppState, login_id: &str) -> AppResult<()> {
    let mut logins = state
        .codex_logins
        .lock()
        .map_err(|_| AppError::internal("codex_logins lock poisoned"))?;
    let pending = logins
        .get_mut(login_id)
        .ok_or_else(|| AppError::not_found("login session not found"))?;
    pending.cancel.cancel();
    if pending.status == CodexAuthState::Pending {
        pending.status = CodexAuthState::Cancelled;
    }
    Ok(())
}

/// Deletes Codex OAuth tokens, clears cached metadata for this provider,
/// and clears `account_meta`.
pub fn logout(state: &AppState, provider_id: &str) -> AppResult<Provider> {
    state.creds.delete(&codex_access_key(provider_id))?;
    state.creds.delete(&codex_refresh_key(provider_id))?;
    let conn = lock_db(state)?;
    crate::provider::capabilities::clear_metadata_for_provider(
        &conn,
        &state.model_meta_cache,
        provider_id,
    )?;
    let rec = repo::provider::set_account_meta(&conn, provider_id, None)?;
    Ok(rec.into_provider(false))
}

/// Ensures a valid Codex access token is available for `provider_id`, refreshing
/// under a per-provider async mutex if expiring within 60s or `force_refresh` is true.
/// Returns `(access_token, account_id)`.
pub async fn ensure_valid_codex_token(
    state: &AppState,
    cfg: &CodexOAuthConfig,
    provider_id: &str,
    force_refresh: bool,
) -> AppResult<(String, Option<String>)> {
    let lock = {
        let mut map = state
            .refresh_locks
            .lock()
            .map_err(|_| AppError::internal("refresh_locks poisoned"))?;
        map.entry(provider_id.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _guard = lock.lock().await;

    let (existing_meta, access_token) = {
        let conn = lock_db(state)?;
        let rec = repo::provider::get(&conn, provider_id)?;
        let token = state.creds.get(&codex_access_key(provider_id))?;
        (rec.account_meta, token)
    };

    let now = repo::now_ms();
    let expiring_soon = existing_meta
        .as_ref()
        .and_then(|m| m.expires_at)
        .map(|exp| exp - now < REFRESH_LEEWAY_MS)
        .unwrap_or(false);

    if !force_refresh && !expiring_soon {
        if let Some(at) = access_token.filter(|s| !s.trim().is_empty()) {
            return Ok((at, existing_meta.and_then(|m| m.account_id)));
        }
    }

    let refresh_token = state
        .creds
        .get(&codex_refresh_key(provider_id))?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::Auth,
                "Codex session expired; please sign in again",
            )
        })?;

    let tokens = post_token_form(
        &state.http,
        &cfg.token_url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh_token),
            ("client_id", &cfg.client_id),
        ],
    )
    .await?;

    let parsed_meta = extract_account_meta(
        Some(&tokens.access_token),
        tokens.id_token.as_deref(),
        tokens.expires_in,
        repo::now_ms(),
    );
    let prev = existing_meta.as_ref();
    let merged_meta = AccountMeta {
        email: parsed_meta
            .email
            .or_else(|| prev.and_then(|m| m.email.clone())),
        plan_type: parsed_meta
            .plan_type
            .or_else(|| prev.and_then(|m| m.plan_type.clone())),
        account_id: parsed_meta
            .account_id
            .or_else(|| prev.and_then(|m| m.account_id.clone())),
        expires_at: parsed_meta
            .expires_at
            .or_else(|| prev.and_then(|m| m.expires_at)),
    };

    state
        .creds
        .set(&codex_access_key(provider_id), &tokens.access_token)?;
    if let Some(rt) = tokens
        .refresh_token
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        state.creds.set(&codex_refresh_key(provider_id), rt)?;
    }

    let prev_account_id = prev
        .and_then(|m| m.account_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let next_account_id = merged_meta
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    {
        let conn = lock_db(state)?;
        repo::provider::set_account_meta(&conn, provider_id, Some(&merged_meta))?;
    }

    if prev_account_id != next_account_id {
        state.model_meta_cache.clear_provider(provider_id);
    }

    Ok((tokens.access_token, merged_meta.account_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ChatEvent, InMemoryCredentialStore, MessageRole, MessageStatus};
    use crate::provider::{adapter_for, ChatMessage, ChatRequest, ProviderConfig};
    use crate::runtime;
    use axum::body::Body;
    use axum::extract::State as AxumState;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::Response;
    use axum::routing::post;
    use axum::Router;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fake_jwt(payload: Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let body = URL_SAFE_NO_PAD.encode(payload.to_string().as_bytes());
        format!("{header}.{body}.sig")
    }

    fn test_state() -> Arc<AppState> {
        let creds = Arc::new(InMemoryCredentialStore::new());
        Arc::new(AppState::new(repo::test_conn(), creds))
    }

    #[derive(Clone, Default)]
    struct OAuthMock {
        token_calls: Arc<AtomicUsize>,
        last_token_body: Arc<std::sync::Mutex<String>>,
        models_response: Arc<std::sync::Mutex<Option<Value>>>,
        refresh_override: Arc<std::sync::Mutex<Option<String>>>,
    }

    async fn spawn_oauth_mock() -> (String, OAuthMock) {
        let mock = OAuthMock::default();
        let app = Router::new()
            .route(
                "/oauth/token",
                post(|AxumState(m): AxumState<OAuthMock>, body: String| async move {
                    let count = m.token_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    if body.contains("grant_type=refresh_token") {
                        if let Some(custom) = m.refresh_override.lock().unwrap().clone() {
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "application/json")
                                .body(Body::from(custom))
                                .unwrap();
                        }
                    }
                    *m.last_token_body.lock().unwrap() = body.clone();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let id_jwt = fake_jwt(json!({
                        "email": "codex@example.com",
                        "https://api.openai.com/auth": {
                            "chatgpt_plan_type": "plus",
                            "chatgpt_account_id": "acct_mock_1"
                        }
                    }));
                    let access = if body.contains("grant_type=refresh_token") {
                        format!("fresh-access-{count}")
                    } else {
                        "initial-access".to_owned()
                    };
                    let refresh = if body.contains("grant_type=refresh_token") {
                        format!("rotated-refresh-{count}")
                    } else {
                        "initial-refresh".to_owned()
                    };
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "access_token": access,
                                "refresh_token": refresh,
                                "id_token": id_jwt,
                                "expires_in": 3600
                            })
                            .to_string(),
                        ))
                        .unwrap()
                }),
            )
            .route(
                "/codex/responses",
                post(|headers: HeaderMap| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth == "Bearer stale-access" {
                        return Response::builder()
                            .status(StatusCode::UNAUTHORIZED)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(
                                json!({"error": {"message": "token expired", "type": "auth_error"}})
                                    .to_string(),
                            ))
                            .unwrap();
                    }
                    let sse = concat!(
                        "event: response.output_text.delta\n",
                        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok-after-refresh\"}\n\n",
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":3}}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/event-stream")
                        .body(Body::from(sse))
                        .unwrap()
                }),
            )
            .route(
                "/codex/models",
                axum::routing::get(|AxumState(m): AxumState<OAuthMock>| async move {
                    match m.models_response.lock().unwrap().clone() {
                        Some(value) => Response::builder()
                            .status(StatusCode::OK)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(value.to_string()))
                            .unwrap(),
                        None => Response::builder()
                            .status(StatusCode::NOT_FOUND)
                            .body(Body::from("not found"))
                            .unwrap(),
                    }
                }),
            )
            .with_state(mock.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), mock)
    }

    #[test]
    fn pkce_s256_vector_and_jwt_claims() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );

        let id_token = fake_jwt(json!({
            "email": "user@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "pro",
                "chatgpt_account_id": "acct_xyz"
            }
        }));
        let meta = extract_account_meta(None, Some(&id_token), Some(3600), 1_000_000);
        assert_eq!(meta.email.as_deref(), Some("user@example.com"));
        assert_eq!(meta.plan_type.as_deref(), Some("pro"));
        assert_eq!(meta.account_id.as_deref(), Some("acct_xyz"));
        assert_eq!(meta.expires_at, Some(4_600_000));
    }

    #[tokio::test]
    async fn oauth_loopback_exchange_and_logout() {
        let (base, _mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };

        let (started, listener, cancel) = start_login(&state, cfg, None).await.unwrap();
        let listener = listener.expect("ephemeral loopback listener should bind");
        let state_bg = state.clone();
        let login_id_bg = started.login_id.clone();
        tokio::spawn(async move {
            run_loopback_listener(listener, &state_bg, login_id_bg, cancel).await;
        });

        let auth_url = Url::parse(&started.auth_url).unwrap();
        let state_param = auth_url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let callback = format!(
            "{}?code=auth-code-123&state={}",
            started.redirect_uri, state_param
        );

        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(&callback)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let html = resp.text().await.unwrap();
        assert!(html.contains("MuseCanvas 登录成功"));

        let status = login_status(&state, &started.login_id).unwrap();
        assert_eq!(status.state, CodexAuthState::Succeeded);
        let provider = status.provider.expect("provider created");
        assert_eq!(provider.preset_id.as_deref(), Some("openai-codex"));
        assert_eq!(provider.auth_mode, AuthMode::CodexOAuth);
        assert!(provider.has_key);
        assert_eq!(
            provider
                .account_meta
                .as_ref()
                .and_then(|m| m.account_id.as_deref()),
            Some("acct_mock_1")
        );
        assert_eq!(
            state
                .creds
                .get(&codex_access_key(&provider.id))
                .unwrap()
                .as_deref(),
            Some("initial-access")
        );
        assert_eq!(
            state
                .creds
                .get(&codex_refresh_key(&provider.id))
                .unwrap()
                .as_deref(),
            Some("initial-refresh")
        );

        let models =
            repo::model::list_for_provider(&lock_db(&state).unwrap(), &provider.id).unwrap();
        assert_eq!(models.len(), 4);

        let logged_out = logout(&state, &provider.id).unwrap();
        assert!(!logged_out.has_key);
        assert_eq!(logged_out.account_meta, None);
        assert_eq!(
            state.creds.get(&codex_access_key(&provider.id)).unwrap(),
            None
        );
        assert_eq!(
            state.creds.get(&codex_refresh_key(&provider.id)).unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn oauth_manual_url_fallback_and_state_mismatch() {
        let (base, _mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };

        // State mismatch rejection
        let (bad_start, _, cancel1) = start_login(&state, cfg.clone(), None).await.unwrap();
        cancel1.cancel();
        let err = complete_login_url(
            &state,
            &bad_start.login_id,
            "http://localhost:1455/auth/callback?code=abc&state=wrong-state",
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);

        // Manual URL completion
        let (good_start, _, cancel2) = start_login(&state, cfg, None).await.unwrap();
        let state_param = Url::parse(&good_start.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let provider = complete_login_url(
            &state,
            &good_start.login_id,
            &format!("http://localhost:1455/auth/callback?code=manual-code&state={state_param}"),
        )
        .await
        .unwrap();
        assert!(cancel2.is_cancelled());
        assert!(provider.has_key);
    }

    #[tokio::test]
    async fn concurrent_refresh_coalesces_into_single_token_call() {
        let (base, mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };

        let provider = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Codex".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: cfg.codex_base_url.clone(),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            let expired_meta = AccountMeta {
                email: Some("old@example.com".into()),
                plan_type: Some("plus".into()),
                account_id: Some("acct_mock_1".into()),
                expires_at: Some(repo::now_ms() - 10_000),
            };
            repo::provider::set_account_meta(&conn, &p.id, Some(&expired_meta)).unwrap()
        };
        state
            .creds
            .set(&codex_access_key(&provider.id), "stale-access")
            .unwrap();
        state
            .creds
            .set(&codex_refresh_key(&provider.id), "old-refresh")
            .unwrap();

        let (r1, r2) = tokio::join!(
            ensure_valid_codex_token(&state, &cfg, &provider.id, false),
            ensure_valid_codex_token(&state, &cfg, &provider.id, false),
        );
        let (t1, _) = r1.unwrap();
        let (t2, _) = r2.unwrap();
        assert_eq!(t1, "fresh-access-1");
        assert_eq!(t2, "fresh-access-1");
        assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn oauth_401_triggers_force_refresh_and_retry_succeeds() {
        let (base, mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };

        let (provider, model, assistant_msg_id) = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Codex".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: cfg.codex_base_url.clone(),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            let meta = AccountMeta {
                email: Some("codex@example.com".into()),
                plan_type: Some("plus".into()),
                account_id: Some("acct_mock_1".into()),
                expires_at: Some(repo::now_ms() + 3_600_000),
            };
            let p = repo::provider::set_account_meta(&conn, &p.id, Some(&meta)).unwrap();
            let m = repo::model::add(&conn, &p.id, "gpt-5.4", "gpt-5.4").unwrap();
            let conv = repo::conversation::create(&conn, "Test").unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "",
                MessageStatus::Streaming,
                Some(&m.id),
            )
            .unwrap();
            (p, m, msg.id)
        };

        state
            .creds
            .set(&codex_access_key(&provider.id), "stale-access")
            .unwrap();
        state
            .creds
            .set(&codex_refresh_key(&provider.id), "refresh-1")
            .unwrap();

        let initial_cfg = ProviderConfig {
            protocol: Protocol::OpenAiResponses,
            base_url: cfg.codex_base_url.clone(),
            api_key: "stale-access".into(),
            auth_mode: AuthMode::CodexOAuth,
            account_id: Some("acct_mock_1".into()),
        };
        let adapter = adapter_for(initial_cfg.clone(), state.http.clone()).unwrap();
        let req = ChatRequest {
            model: model.remote_id,
            system: None,
            messages: vec![ChatMessage {
                role: MessageRole::User,
                content: "hello".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_call_name: None,
                images: Vec::new(),
            }],
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            thinking: None,
            reasoning_summary: crate::contract::ReasoningSummaryMode::Off,
        };

        let mut events = Vec::new();
        let state_ref = state.clone();
        let pid = provider.id.clone();
        let cfg_clone = cfg.clone();
        let mut retry_cfg = initial_cfg;
        let outcome = runtime::run_stream_with_retry(
            state.db.as_ref(),
            adapter.as_ref(),
            &assistant_msg_id,
            req,
            CancellationToken::new(),
            Some(|| async move {
                let (token, acct) =
                    ensure_valid_codex_token(&state_ref, &cfg_clone, &pid, true).await?;
                retry_cfg.api_key = token;
                retry_cfg.account_id = acct;
                adapter_for(retry_cfg, state_ref.http.clone())
            }),
            |ev| events.push(ev),
        )
        .await;

        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(outcome.content, "ok-after-refresh");
        assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
        assert!(events.iter().any(|e| matches!(e, ChatEvent::Done)));
        assert!(!events.iter().any(|e| matches!(e, ChatEvent::Error { .. })));
    }

    #[test]
    fn persist_codex_login_chunks_large_jwt_under_windows_utf16_limit() {
        use crate::contract::CredentialStore;
        use crate::credential::ChunkedStore;

        struct WinLimited(InMemoryCredentialStore);
        impl CredentialStore for WinLimited {
            fn set(&self, key: &str, secret: &str) -> AppResult<()> {
                if secret.encode_utf16().count() * 2 > 2560 {
                    return Err(AppError::internal("UTF-16 limit exceeded"));
                }
                self.0.set(key, secret)
            }
            fn get(&self, key: &str) -> AppResult<Option<String>> {
                self.0.get(key)
            }
            fn delete(&self, key: &str) -> AppResult<()> {
                self.0.delete(key)
            }
        }

        let creds = Arc::new(ChunkedStore::new(
            WinLimited(InMemoryCredentialStore::new()),
        ));
        let state = AppState::new(repo::test_conn(), creds.clone());
        let access_jwt = format!("eyJ{}", "x".repeat(2397));
        let refresh_tok = format!("rt_{}", "r".repeat(1797));
        let id_jwt = fake_jwt(json!({
            "email": "longjwt@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "plus",
                "chatgpt_account_id": "acct_long"
            }
        }));

        let provider = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            None,
            TokenResponse {
                access_token: access_jwt.clone(),
                refresh_token: Some(refresh_tok.clone()),
                id_token: Some(id_jwt),
                expires_in: Some(3600),
            },
        )
        .unwrap();

        assert!(provider.has_key);
        assert_eq!(
            provider
                .account_meta
                .as_ref()
                .and_then(|m| m.email.as_deref()),
            Some("longjwt@example.com")
        );
        assert_eq!(
            creds
                .get(&codex_access_key(&provider.id))
                .unwrap()
                .as_deref(),
            Some(access_jwt.as_str())
        );
        assert_eq!(
            creds
                .get(&codex_refresh_key(&provider.id))
                .unwrap()
                .as_deref(),
            Some(refresh_tok.as_str())
        );
        let models =
            repo::model::list_for_provider(&lock_db(&state).unwrap(), &provider.id).unwrap();
        assert_eq!(models.len(), CODEX_DEFAULT_MODELS.len());
    }

    #[test]
    fn persist_codex_login_rolls_back_new_provider_on_cred_failure() {
        use crate::contract::CredentialStore;

        struct FailingStore;
        impl CredentialStore for FailingStore {
            fn set(&self, _key: &str, _secret: &str) -> AppResult<()> {
                Err(AppError::internal("simulated keyring failure"))
            }
            fn get(&self, _key: &str) -> AppResult<Option<String>> {
                Ok(None)
            }
            fn delete(&self, _key: &str) -> AppResult<()> {
                Ok(())
            }
        }

        let state = AppState::new(repo::test_conn(), Arc::new(FailingStore));
        let err = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            None,
            TokenResponse {
                access_token: "access".into(),
                refresh_token: Some("refresh".into()),
                id_token: None,
                expires_in: Some(3600),
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        let providers = repo::provider::list(&lock_db(&state).unwrap()).unwrap();
        assert!(providers.is_empty());
    }

    #[test]
    fn pure_oauth_helpers_cover_invalid_inputs_and_fallbacks() {
        assert!(decode_jwt_claims("no-dots").is_none());
        assert!(decode_jwt_claims("a.!!!.c").is_none());
        assert!(decode_jwt_claims(&format!("a.{}.c", URL_SAFE_NO_PAD.encode("not-json")))
            .is_none());
        let padded = format!(
            "a.{}.c",
            URL_SAFE_NO_PAD.encode(br#"{"email":"e"}"#) + "=="
        );
        assert_eq!(
            decode_jwt_claims(&padded).unwrap()["email"],
            "e"
        );
        assert_eq!(
            decode_jwt_claims(&fake_jwt(json!({"email":"e"})))
                .unwrap()["email"],
            "e"
        );

        let mut bad_cfg = CodexOAuthConfig::default();
        bad_cfg.authorize_url = "not a url".into();
        assert!(build_authorize_url(&bad_cfg, "c", "s").is_err());

        let access = fake_jwt(json!({
            "email": "access@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "plus",
                "chatgpt_account_id": "acct_access"
            }
        }));
        let meta = extract_account_meta(Some(&access), None, None, 100);
        assert_eq!(meta.email.as_deref(), Some("access@example.com"));
        assert_eq!(meta.plan_type.as_deref(), Some("plus"));
        assert_eq!(meta.account_id.as_deref(), Some("acct_access"));
        assert_eq!(meta.expires_at, None);

        // ID token wins for email; missing auth fields fall back to access token claims.
        let id = fake_jwt(json!({"email": "id@example.com"}));
        let mixed = extract_account_meta(Some(&access), Some(&id), Some(2), 100);
        assert_eq!(mixed.email.as_deref(), Some("id@example.com"));
        assert_eq!(mixed.account_id.as_deref(), Some("acct_access"));
        assert_eq!(mixed.expires_at, Some(2100));
        let empty = extract_account_meta(None, None, None, 100);
        assert_eq!(empty.email, None);
        assert_eq!(empty.account_id, None);

        let auth = oauth_http_error(401, r#"{"error_description":"bad grant"}"#);
        assert_eq!(auth.kind, ErrorKind::Auth);
        assert!(auth.message.contains("bad grant"));
        assert_eq!(oauth_http_error(403, r#"{"error":"denied"}"#).kind, ErrorKind::Auth);
        assert_eq!(oauth_http_error(429, "").kind, ErrorKind::RateLimit);
        let provider_err = oauth_http_error(500, "plain failure");
        assert_eq!(provider_err.kind, ErrorKind::Provider);
        assert!(provider_err.message.contains("plain failure"));
        assert_eq!(oauth_http_error(503, "   ").message, "OAuth HTTP 503");

        assert!(parse_callback_query("not a url").is_err());
        let err = parse_callback_query(
            "http://localhost/cb?error=access_denied&error_description=user_denied&ignored=1",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert!(err.message.contains("user_denied"));
        assert!(parse_callback_query("http://localhost/cb?error=access_denied")
            .unwrap_err()
            .message
            .contains("access_denied"));
        let (code, state_param, desc) =
            parse_callback_query("http://localhost/cb?code=abc&state=st&error_description=note&x=y")
                .unwrap();
        assert_eq!(code.as_deref(), Some("abc"));
        assert_eq!(state_param.as_deref(), Some("st"));
        assert_eq!(desc.as_deref(), Some("note"));

        assert_eq!(loopback_port("http://127.0.0.1:9999/cb"), 9999);
        assert_eq!(loopback_port("http://127.0.0.1/cb"), 1455);
        assert_eq!(loopback_port("bad"), 1455);
    }

    #[tokio::test]
    async fn post_token_form_classifies_http_json_and_transport_errors() {
        let app = Router::new()
            .route(
                "/ok",
                post(|| async {
                    axum::Json(json!({
                        "access_token": "at",
                        "refresh_token": "rt",
                        "expires_in": 10
                    }))
                }),
            )
            .route("/badjson", post(|| async { "not json" }))
            .route(
                "/401",
                post(|| async {
                    (
                        StatusCode::UNAUTHORIZED,
                        axum::Json(json!({"error": "invalid_grant"})),
                    )
                }),
            )
            .route(
                "/429",
                post(|| async { (StatusCode::TOO_MANY_REQUESTS, "slow down") }),
            )
            .route(
                "/500",
                post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "") }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();
        let params = [("grant_type", "refresh_token"), ("refresh_token", "r")];
        let ok = post_token_form(&client, &format!("{base}/ok"), &params)
            .await
            .unwrap();
        assert_eq!(ok.access_token, "at");
        assert_eq!(ok.refresh_token.as_deref(), Some("rt"));
        assert!(post_token_form(&client, &format!("{base}/badjson"), &params)
            .await
            .unwrap_err()
            .message
            .contains("invalid OAuth token JSON"));
        assert_eq!(
            post_token_form(&client, &format!("{base}/401"), &params)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Auth
        );
        assert_eq!(
            post_token_form(&client, &format!("{base}/429"), &params)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::RateLimit
        );
        assert_eq!(
            post_token_form(&client, &format!("{base}/500"), &params)
                .await
                .unwrap_err()
                .message,
            "OAuth HTTP 500"
        );
        let transport = post_token_form(&client, "http://[::1", &params)
            .await
            .unwrap_err();
        assert_eq!(transport.kind, ErrorKind::Network);
        handle.abort();
    }

    #[tokio::test]
    async fn persist_login_failure_refresh_rollback_and_existing_provider_paths() {
        use crate::contract::CredentialStore;
        use std::sync::atomic::AtomicUsize;

        struct FailSecondSet {
            calls: AtomicUsize,
            inner: InMemoryCredentialStore,
        }
        impl CredentialStore for FailSecondSet {
            fn set(&self, key: &str, secret: &str) -> AppResult<()> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 1 {
                    return Err(AppError::internal("refresh store failed"));
                }
                self.inner.set(key, secret)
            }
            fn get(&self, key: &str) -> AppResult<Option<String>> {
                self.inner.get(key)
            }
            fn delete(&self, key: &str) -> AppResult<()> {
                self.inner.delete(key)
            }
        }

        let failing_state = AppState::new(
            repo::test_conn(),
            Arc::new(FailSecondSet {
                calls: AtomicUsize::new(0),
                inner: InMemoryCredentialStore::new(),
            }),
        );
        let err = persist_codex_login(
            &failing_state,
            &CodexOAuthConfig::default(),
            None,
            TokenResponse {
                access_token: "access".into(),
                refresh_token: Some("refresh".into()),
                id_token: None,
                expires_in: Some(3600),
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(repo::provider::list(&lock_db(&failing_state).unwrap())
            .unwrap()
            .is_empty());

        // Unknown target provider id propagates NotFound before storing credentials.
        let state = test_state();
        let err = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            Some("missing-provider"),
            TokenResponse {
                access_token: "a".into(),
                refresh_token: None,
                id_token: None,
                expires_in: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        // First login creates provider + default models; second updates existing provider.
        let id_token = fake_jwt(json!({
            "email": "first@example.com",
            "https://api.openai.com/auth": {"chatgpt_account_id": "acct_first"}
        }));
        let first = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            None,
            TokenResponse {
                access_token: "access-1".into(),
                refresh_token: Some("refresh-1".into()),
                id_token: Some(id_token),
                expires_in: Some(3600),
            },
        )
        .unwrap();
        let second = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            Some(&first.id),
            TokenResponse {
                access_token: "access-2".into(),
                refresh_token: Some("   ".into()),
                id_token: None,
                expires_in: None,
            },
        )
        .unwrap();
        assert_eq!(second.id, first.id);
        assert!(second.account_meta.as_ref().unwrap().account_id.is_none());
        let models =
            repo::model::list_for_provider(&lock_db(&state).unwrap(), &first.id).unwrap();
        assert_eq!(models.len(), CODEX_DEFAULT_MODELS.len());
        assert_eq!(
            state
                .creds
                .get(&codex_refresh_key(&first.id))
                .unwrap()
                .as_deref(),
            Some("refresh-1")
        );
    }

    #[tokio::test]
    async fn finish_login_error_cancellation_and_idempotent_paths() {
        let (base, _mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };
        assert_eq!(
            complete_login_url(&state, "missing-login", "http://localhost/cb")
                .await
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            login_status(&state, "missing-login").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            cancel_login(&state, "missing-login").unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Invalid callback URL marks login failed.
        let (started, _, _) = start_login(&state, cfg.clone(), None).await.unwrap();
        assert_eq!(
            complete_login_url(&state, &started.login_id, "not a url")
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            login_status(&state, &started.login_id).unwrap().state,
            CodexAuthState::Failed
        );

        // Missing code with correct state.
        let (started2, _, _) = start_login(&state, cfg.clone(), None).await.unwrap();
        let st = Url::parse(&started2.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(
            complete_login_url(
                &state,
                &started2.login_id,
                &format!("http://localhost/cb?state={st}")
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        // Cancelled session short-circuits completion.
        let (started3, _, cancel3) = start_login(&state, cfg.clone(), None).await.unwrap();
        cancel_login(&state, &started3.login_id).unwrap();
        assert!(cancel3.is_cancelled());
        cancel_login(&state, &started3.login_id).unwrap();
        assert_eq!(
            login_status(&state, &started3.login_id).unwrap().state,
            CodexAuthState::Cancelled
        );
        assert_eq!(
            complete_login_url(&state, &started3.login_id, "http://localhost/cb?code=c")
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        // OAuth error query marks login failed.
        let (started4, _, _) = start_login(&state, cfg.clone(), None).await.unwrap();
        assert_eq!(
            complete_login_url(
                &state,
                &started4.login_id,
                "http://localhost/cb?error=access_denied&error_description=no"
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Auth
        );

        // Token endpoint failure marks login failed.
        let mut bad_cfg = cfg.clone();
        bad_cfg.token_url = "http://[::1".into();
        let (started5, _, _) = start_login(&state, bad_cfg, None).await.unwrap();
        let st5 = Url::parse(&started5.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let err = complete_login_url(
            &state,
            &started5.login_id,
            &format!("http://localhost/cb?code=c&state={st5}"),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        let failed = login_status(&state, &started5.login_id).unwrap();
        assert_eq!(failed.state, CodexAuthState::Failed);
        assert!(failed.error.is_some());

        // Successful login is idempotent and cancel after success keeps Succeeded state.
        let (started6, _, _) = start_login(&state, cfg, None).await.unwrap();
        let st6 = Url::parse(&started6.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let callback = format!("http://localhost/cb?code=code-6&state={st6}");
        let provider = complete_login_url(&state, &started6.login_id, &callback)
            .await
            .unwrap();
        let again = complete_login_url(&state, &started6.login_id, &callback)
            .await
            .unwrap();
        assert_eq!(provider.id, again.id);
        cancel_login(&state, &started6.login_id).unwrap();
        assert_eq!(
            login_status(&state, &started6.login_id).unwrap().state,
            CodexAuthState::Succeeded
        );
        // mark_login_failed must not overwrite a succeeded session.
        mark_login_failed(
            &state,
            &started6.login_id,
            AppError::internal("late failure"),
        );
        let status = login_status(&state, &started6.login_id).unwrap();
        assert_eq!(status.state, CodexAuthState::Succeeded);
        assert!(status.error.is_none());
    }

    #[tokio::test]
    async fn loopback_listener_handles_not_found_error_callback_and_cancel() {
        let (base, _mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let (started, listener, cancel) = start_login(&state, cfg.clone(), None).await.unwrap();
        let listener = listener.unwrap();
        let root = started
            .redirect_uri
            .split("/auth/callback")
            .next()
            .unwrap()
            .to_owned();
        let state_bg = state.clone();
        let login_id = started.login_id.clone();
        let handle = tokio::spawn(async move {
            run_loopback_listener(listener, &state_bg, login_id, cancel).await;
        });
        let not_found = client.get(format!("{root}/nope")).send().await.unwrap();
        assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
        let st = Url::parse(&started.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let ok = client
            .get(format!("{root}/auth/callback?code=c&state={st}"))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        handle.await.unwrap();

        // Invalid callback receives the failure HTML page and the listener exits.
        let (started_err, listener_err, cancel_err) = start_login(&state, cfg.clone(), None).await.unwrap();
        let listener_err = listener_err.unwrap();
        let root_err = started_err
            .redirect_uri
            .split("/auth/callback")
            .next()
            .unwrap()
            .to_owned();
        let state_bg = state.clone();
        let login_err = started_err.login_id.clone();
        let handle_err = tokio::spawn(async move {
            run_loopback_listener(listener_err, &state_bg, login_err, cancel_err).await;
        });
        let bad = client
            .get(format!("{root_err}/auth/callback?code=c&state=wrong"))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        assert!(bad.text().await.unwrap().contains("登录失败"));
        handle_err.await.unwrap();

        // Pre-cancelled token exits listener immediately.
        let (_started_c, listener_c, cancel_c) = start_login(&state, cfg, None).await.unwrap();
        cancel_c.cancel();
        run_loopback_listener(listener_c.unwrap(), &state, "cancelled".into(), cancel_c).await;
    }

    #[tokio::test]
    async fn remote_model_sync_and_refresh_metadata_branches() {
        let (base, mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };
        *mock.models_response.lock().unwrap() = Some(json!({
            "models": [{"id": "remote-1", "display_name": "Remote One", "context_window": 4096}]
        }));
        let (started, _, _) = start_login(&state, cfg.clone(), None).await.unwrap();
        let st = Url::parse(&started.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let provider = complete_login_url(
            &state,
            &started.login_id,
            &format!("http://localhost/cb?code=c&state={st}"),
        )
        .await
        .unwrap();
        let models =
            repo::model::list_for_provider(&lock_db(&state).unwrap(), &provider.id).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].remote_id, "remote-1");

        // Unexpired token returns without contacting the token endpoint.
        let calls_before = mock.token_calls.load(Ordering::SeqCst);
        let (token, acct) = ensure_valid_codex_token(&state, &cfg, &provider.id, false)
            .await
            .unwrap();
        assert_eq!(token, "initial-access");
        assert_eq!(acct.as_deref(), Some("acct_mock_1"));
        assert_eq!(mock.token_calls.load(Ordering::SeqCst), calls_before);

        // Expired with no refresh token errors Auth.
        let no_refresh_provider = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "No refresh".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: cfg.codex_base_url.clone(),
                    preset_id: None,
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            let meta = AccountMeta {
                email: None,
                plan_type: None,
                account_id: None,
                expires_at: Some(0),
            };
            repo::provider::set_account_meta(&conn, &p.id, Some(&meta)).unwrap()
        };
        let err = ensure_valid_codex_token(&state, &cfg, &no_refresh_provider.id, false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert!(err.message.contains("sign in again"));

        // Refresh response lacking id_token/expires keeps previous metadata and skips refresh update.
        state
            .creds
            .set(&codex_access_key(&provider.id), "expiring-access")
            .unwrap();
        state
            .creds
            .set(&codex_refresh_key(&provider.id), "old-refresh")
            .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            let meta = AccountMeta {
                email: Some("keep@example.com".into()),
                plan_type: Some("plus".into()),
                account_id: Some("acct_old".into()),
                expires_at: Some(1),
            };
            repo::provider::set_account_meta(&conn, &provider.id, Some(&meta)).unwrap();
        }
        *mock.refresh_override.lock().unwrap() =
            Some(json!({ "access_token": "fresh-minimal" }).to_string());
        let (fresh, merged_acct) = ensure_valid_codex_token(&state, &cfg, &provider.id, true)
            .await
            .unwrap();
        assert_eq!(fresh, "fresh-minimal");
        assert_eq!(merged_acct.as_deref(), Some("acct_old"));
        let meta = repo::provider::get(&lock_db(&state).unwrap(), &provider.id)
            .unwrap()
            .account_meta
            .unwrap();
        assert_eq!(meta.email.as_deref(), Some("keep@example.com"));
        assert_eq!(meta.plan_type.as_deref(), Some("plus"));
        assert_eq!(
            state
                .creds
                .get(&codex_refresh_key(&provider.id))
                .unwrap()
                .as_deref(),
            Some("old-refresh")
        );

        // Refresh returning a new account id + refresh token clears cached provider metadata.
        let new_id_token = fake_jwt(json!({
            "email": "new@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "pro",
                "chatgpt_account_id": "acct_new"
            }
        }));
        *mock.refresh_override.lock().unwrap() = Some(
            json!({
                "access_token": "fresh-full",
                "refresh_token": "rotated-refresh",
                "id_token": new_id_token,
                "expires_in": 3600
            })
            .to_string(),
        );
        let (fresh2, acct2) = ensure_valid_codex_token(&state, &cfg, &provider.id, true)
            .await
            .unwrap();
        assert_eq!(fresh2, "fresh-full");
        assert_eq!(acct2.as_deref(), Some("acct_new"));
        let meta2 = repo::provider::get(&lock_db(&state).unwrap(), &provider.id)
            .unwrap()
            .account_meta
            .unwrap();
        assert_eq!(meta2.email.as_deref(), Some("new@example.com"));
        assert_eq!(
            state
                .creds
                .get(&codex_refresh_key(&provider.id))
                .unwrap()
                .as_deref(),
            Some("rotated-refresh")
        );
    }

    #[tokio::test]
    async fn poisoned_locks_return_internal_errors() {
        let state = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.db.lock().unwrap();
            panic!("poison db");
        }));
        let err = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            None,
            TokenResponse {
                access_token: "a".into(),
                refresh_token: None,
                id_token: None,
                expires_in: None,
            },
        )
        .unwrap_err();
        assert!(err.message.contains("database lock poisoned"));
        assert!(logout(&state, "p").unwrap_err().message.contains("database lock poisoned"));

        let state2 = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state2.codex_logins.lock().unwrap();
            panic!("poison logins");
        }));
        assert!(start_login(&state2, CodexOAuthConfig::default(), None)
            .await
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));
        assert!(login_status(&state2, "id")
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));
        assert!(cancel_login(&state2, "id")
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));

        let state3 = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state3.refresh_locks.lock().unwrap();
            panic!("poison refresh");
        }));
        assert!(ensure_valid_codex_token(
            &state3,
            &CodexOAuthConfig::default(),
            "p",
            false
        )
        .await
        .unwrap_err()
        .message
        .contains("refresh_locks poisoned"));
    }
}
