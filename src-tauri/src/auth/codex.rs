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

struct TokenFormResult {
    tokens: TokenResponse,
    request_bytes: u64,
    response_bytes: u64,
}

async fn post_token_form(
    http: &reqwest::Client,
    token_url: &str,
    params: &[(&str, &str)],
    cancel: &CancellationToken,
) -> AppResult<TokenFormResult> {
    let encoded: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    let request_bytes = encoded.len() as u64;
    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(AppError::new(ErrorKind::Network, "OAuth request cancelled"));
        }
        res = http
            .post(token_url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encoded)
            .send() => res.map_err(|e| {
                AppError::new(ErrorKind::Network, format!("OAuth request failed: {e}"))
            })?,
    };
    let status = resp.status();
    let text = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(AppError::new(ErrorKind::Network, "OAuth response read cancelled"));
        }
        res = resp.text() => res.map_err(|e| {
            AppError::new(
                ErrorKind::Network,
                format!("OAuth response read failed: {e}"),
            )
        })?,
    };
    let response_bytes = text.len() as u64;
    if !status.is_success() {
        return Err(oauth_http_error(status.as_u16(), &text));
    }
    let tokens = serde_json::from_str(&text).map_err(|e| {
        AppError::new(
            ErrorKind::Provider,
            format!("invalid OAuth token JSON: {e}"),
        )
    })?;
    Ok(TokenFormResult {
        tokens,
        request_bytes,
        response_bytes,
    })
}

struct InflightCleanup<'a> {
    state: &'a AppState,
    key: String,
}

impl Drop for InflightCleanup<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.inflight.lock() {
            map.remove(&self.key);
        }
    }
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
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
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
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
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
    crate::commands::settings::register_outbound_db(&state.db);

    let exchange_cancel = CancellationToken::new();
    let exchange_key = format!("codex-login:{login_id}:{}", repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(exchange_key.clone(), exchange_cancel.clone());
    }
    let exchange_guard = InflightCleanup {
        state,
        key: exchange_key.clone(),
    };

    {
        let conn = lock_db(state)?;
        if let Err(e) = crate::runtime::ensure_outbound_allowed(
            &conn,
            &cfg.token_url,
            "oauth",
            None,
            Some(login_id),
        ) {
            mark_login_failed(state, login_id, e.clone());
            return Err(e);
        }
    }

    let exchange = post_token_form(
        &state.http,
        &cfg.token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &cfg.redirect_uri),
            ("client_id", &cfg.client_id),
            ("code_verifier", &code_verifier),
        ],
        &exchange_cancel,
    )
    .await;
    drop(exchange_guard);
    let tokens = match exchange {
        Ok(result) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &cfg.token_url,
                "oauth",
                result
                    .request_bytes
                    .saturating_add(result.response_bytes),
                "allowed",
                None,
                Some(login_id),
            );
            result.tokens
        }
        Err(e) => {
            let outcome = if exchange_cancel.is_cancelled() {
                "cancelled"
            } else {
                "error"
            };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &cfg.token_url,
                "oauth",
                0,
                outcome,
                None,
                Some(&exchange_key),
            );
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
        let list_cancel = CancellationToken::new();
        let list_key = format!("codex-models:{login_id}:{}", repo::new_id());
        if let Ok(mut map) = state.inflight.lock() {
            map.insert(list_key.clone(), list_cancel.clone());
        }
        let _list_guard = InflightCleanup {
            state,
            key: list_key.clone(),
        };
        let can_list_models = match lock_db(state) {
            Ok(conn) => crate::runtime::ensure_outbound_allowed(
                &conn,
                &provider.base_url,
                "model",
                None,
                Some(login_id),
            )
            .is_ok(),
            Err(_) => false,
        };
        if can_list_models {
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
            match crate::provider::adapter_for(adapter_cfg, state.http.clone()) {
                Err(_) => {
                    crate::runtime::record_outbound_audit_db(
                        state.db.as_ref(),
                        &provider.base_url,
                        "model",
                        0,
                        "error",
                        None,
                        Some(login_id),
                    );
                }
                Ok(adapter) => {
                    let outcome: AppResult<Vec<crate::contract::RemoteModel>> = tokio::select! {
                        biased;
                        _ = list_cancel.cancelled() => Err(AppError::new(
                            ErrorKind::Network,
                            "模型列表获取已取消",
                        )),
                        res = tokio::time::timeout(Duration::from_secs(8), adapter.list_models()) => match res {
                            Ok(inner) => inner,
                            Err(_) => Err(AppError::new(ErrorKind::Network, "模型列表获取超时")),
                        },
                    };
                    let was_cancelled = list_cancel.is_cancelled();
                    match outcome {
                        Ok(remote_models) => {
                            let bytes = serde_json::to_vec(&remote_models)
                                .map(|value| value.len() as u64)
                                .unwrap_or(0);
                            crate::runtime::record_outbound_audit_db(
                                state.db.as_ref(),
                                &provider.base_url,
                                "model",
                                bytes,
                                "allowed",
                                None,
                                Some(login_id),
                            );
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
                                    if let Ok(existing) =
                                        repo::model::list_for_provider(&conn, &provider.id)
                                    {
                                        for m in existing {
                                            let _ = repo::model::delete(&conn, &m.id);
                                        }
                                        for rm in remote_models {
                                            let _ = repo::model::add(
                                                &conn,
                                                &provider.id,
                                                &rm.remote_id,
                                                &rm.name,
                                            );
                                        }
                                    }
                                    synced_remote = true;
                                }
                            }
                        }
                        Err(_) => {
                            let audit_outcome = if was_cancelled {
                                "cancelled"
                            } else {
                                "error"
                            };
                            crate::runtime::record_outbound_audit_db(
                                state.db.as_ref(),
                                &provider.base_url,
                                "model",
                                0,
                                audit_outcome,
                                None,
                                Some(login_id),
                            );
                        }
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

/// Cancels a pending login session and stops its loopback listener and token exchange.
pub fn cancel_login(state: &AppState, login_id: &str) -> AppResult<()> {
    {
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
    }
    let exchange_prefix = format!("codex-login:{login_id}:");
    let models_prefix = format!("codex-models:{login_id}:");
    if let Ok(map) = state.inflight.lock() {
        for (key, token) in map.iter() {
            if key.starts_with(&exchange_prefix) || key.starts_with(&models_prefix) {
                token.cancel();
            }
        }
    }
    Ok(())
}

/// Deletes Codex OAuth tokens, clears cached metadata for this provider,
/// and clears `account_meta`.
pub fn logout(state: &AppState, provider_id: &str) -> AppResult<Provider> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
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
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    crate::commands::settings::register_outbound_db(&state.db);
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

    let refresh_cancel = CancellationToken::new();
    let inflight_key = format!("codex-refresh:{provider_id}:{}", repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), refresh_cancel.clone());
    }
    let refresh_guard = InflightCleanup {
        state,
        key: inflight_key.clone(),
    };
    {
        let conn = lock_db(state)?;
        crate::runtime::ensure_outbound_allowed(
            &conn,
            &cfg.token_url,
            "oauth",
            None,
            Some(&inflight_key),
        )?;
    }

    let refresh_result = post_token_form(
        &state.http,
        &cfg.token_url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh_token),
            ("client_id", &cfg.client_id),
        ],
        &refresh_cancel,
    )
    .await;
    let was_cancelled = refresh_cancel.is_cancelled();
    drop(refresh_guard);
    let tokens = match refresh_result {
        Ok(result) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &cfg.token_url,
                "oauth",
                result
                    .request_bytes
                    .saturating_add(result.response_bytes),
                "allowed",
                None,
                Some(&inflight_key),
            );
            result.tokens
        }
        Err(err) => {
            let outcome = if was_cancelled { "cancelled" } else { "error" };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &cfg.token_url,
                "oauth",
                0,
                outcome,
                None,
                Some(&inflight_key),
            );
            return Err(err);
        }
    };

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
    use axum::routing::{get, post};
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
    }

    async fn spawn_oauth_mock() -> (String, OAuthMock) {
        let mock = OAuthMock::default();
        let app = Router::new()
            .route(
                "/oauth/token",
                post(|AxumState(m): AxumState<OAuthMock>, body: String| async move {
                    let count = m.token_calls.fetch_add(1, Ordering::SeqCst) + 1;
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
    async fn maintenance_blocks_shared_oauth_exchange_refresh_and_credential_writes() {
        let state = test_state();
        let cfg = CodexOAuthConfig::default();
        let provider = {
            let conn = lock_db(&state).unwrap();
            repo::provider::create(&conn, &NewProvider {
                name: "Existing Codex".into(), protocol: Protocol::OpenAiResponses,
                base_url: cfg.codex_base_url.clone(), preset_id: Some(CODEX_PRESET_ID.into()),
                api_key: None, auth_mode: Some(AuthMode::CodexOAuth),
            }).unwrap()
        };
        state.creds.set(&codex_access_key(&provider.id), "maintenance-access-original").unwrap();
        state.creds.set(&codex_refresh_key(&provider.id), "maintenance-refresh-original").unwrap();
        let maintenance = crate::backup::maintenance::begin_maintenance(&state.db).unwrap();
        let errors = [
            // Loopback callbacks and pasted callback URLs share this internal helper.
            finish_login_from_url(&state, "unstarted-login", "http://localhost/auth/callback?code=unused")
                .await.unwrap_err(),
            ensure_valid_codex_token(&state, &cfg, &provider.id, true).await.unwrap_err(),
            persist_codex_login(&state, &cfg, Some(&provider.id), TokenResponse {
                access_token: "must-not-store-access".into(), refresh_token: Some("must-not-store-refresh".into()),
                id_token: None, expires_in: Some(3600),
            }).unwrap_err(),
            logout(&state, &provider.id).unwrap_err(),
        ];
        assert!(errors.iter().all(|error| error.message.contains("维护")));
        assert!(state.inflight.lock().unwrap().is_empty());
        assert!(state.refresh_locks.lock().unwrap().is_empty());
        assert_eq!(state.creds.get(&codex_access_key(&provider.id)).unwrap().as_deref(),
            Some("maintenance-access-original"));
        assert_eq!(state.creds.get(&codex_refresh_key(&provider.id)).unwrap().as_deref(),
            Some("maintenance-refresh-original"));
        let conn = lock_db(&state).unwrap();
        assert_eq!(repo::provider::get(&conn, &provider.id).unwrap().name, "Existing Codex");
        assert!(repo::settings::list_outbound_audit(&conn, Some(10)).unwrap().is_empty());
        drop(conn);
        drop(maintenance);
        logout(&state, &provider.id).unwrap();
        assert!(state.creds.get(&codex_access_key(&provider.id)).unwrap().is_none());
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

        let limited = WinLimited(InMemoryCredentialStore::new());
        assert!(limited.set("too-long", &"x".repeat(1281)).is_err());
        limited.set("direct", "value").unwrap();
        assert_eq!(limited.get("direct").unwrap().as_deref(), Some("value"));
        limited.delete("direct").unwrap();
        assert_eq!(limited.get("direct").unwrap(), None);
        let creds = Arc::new(ChunkedStore::new(limited));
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

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    fn host_port(base: &str) -> String {
        let url = Url::parse(base).unwrap();
        format!(
            "{}:{}",
            url.host_str().unwrap(),
            url.port().unwrap_or_else(|| if url.scheme() == "https" { 443 } else { 80 })
        )
    }

    #[tokio::test]
    async fn refresh_audits_allowed_blocked_and_cancelled_with_real_host_and_bytes() {
        use std::sync::atomic::Ordering;
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        runtime::set_strict_offline_active(false);
        let (base, mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            token_url: format!("{base}/oauth/token"),
            codex_base_url: format!("{base}/codex"),
            ..CodexOAuthConfig::default()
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
            repo::provider::set_account_meta(
                &conn,
                &p.id,
                Some(&AccountMeta {
                    email: None,
                    plan_type: None,
                    account_id: Some("acct-1".into()),
                    expires_at: Some(1),
                }),
            )
            .unwrap()
        };
        state
            .creds
            .set(&codex_refresh_key(&provider.id), "refresh-1")
            .unwrap();
        let eventual_dest = host_port(&base);

        let (token, _) = ensure_valid_codex_token(&state, &cfg, &provider.id, true)
            .await
            .unwrap();
        assert_eq!(token, "fresh-access-1");
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let allowed = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "allowed")
                .expect("refresh allowed audit");
            assert_eq!(allowed.destination, eventual_dest);
            assert!(allowed.bytes > 0);
        }

        // DB strict offline with stale atomic=false must block before network and audit host.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        runtime::set_strict_offline_active(false);
        let err = ensure_valid_codex_token(&state, &cfg, &provider.id, true)
            .await
            .unwrap_err();
        assert!(err.message.contains("离线"));
        assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let blocked = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "blocked_offline")
                .expect("refresh blocked audit");
            assert_eq!(blocked.destination, eventual_dest);
            assert_eq!(blocked.bytes, 0);
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }

        // Cancellation mid-refresh removes inflight entry and audits cancelled.
        let slow_app = Router::new().route(
            "/oauth/token",
            post(|| async {
                tokio::time::sleep(Duration::from_millis(800)).await;
                axum::Json(json!({"access_token":"late","expires_in":3600}))
            }),
        );
        let slow_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow_addr = slow_listener.local_addr().unwrap();
        let slow_server = tokio::spawn(async move {
            let _ = axum::serve(slow_listener, slow_app).await;
        });
        let slow_cfg = CodexOAuthConfig {
            token_url: format!("http://{slow_addr}/oauth/token"),
            ..cfg.clone()
        };
        {
            let conn = lock_db(&state).unwrap();
            repo::provider::set_account_meta(
                &conn,
                &provider.id,
                Some(&AccountMeta {
                    email: None,
                    plan_type: None,
                    account_id: Some("acct-1".into()),
                    expires_at: Some(1),
                }),
            )
            .unwrap();
        }
        let st = state.clone();
        let pid = provider.id.clone();
        let slow_cfg_clone = slow_cfg.clone();
        let handle = tokio::spawn(async move {
            ensure_valid_codex_token(&st, &slow_cfg_clone, &pid, true).await
        });
        let prefix = format!("codex-refresh:{}:", provider.id);
        let token = {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            loop {
                let found = state
                    .inflight
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(k, _)| k.starts_with(&prefix))
                    .map(|(_, t)| t.clone());
                if let Some(t) = found {
                    break t;
                }
                if tokio::time::Instant::now() >= deadline {
                    panic!("refresh did not register inflight token");
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        token.cancel();
        let err = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("cancelled refresh must abort promptly")
            .unwrap()
            .unwrap_err();
        assert!(err.message.to_ascii_lowercase().contains("cancel"));
        state
            .inflight
            .lock()
            .unwrap()
            .insert("unrelated-inflight".into(), CancellationToken::new());
        assert!(state
            .inflight
            .lock()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with(&prefix)));
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let cancelled = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "cancelled")
                .expect("refresh cancelled audit");
            assert_eq!(cancelled.destination, slow_addr.to_string());
            assert_eq!(cancelled.bytes, 0);
        }
        slow_server.abort();
    }

    #[tokio::test]
    async fn login_exchange_checks_db_offline_and_audits_models_error_and_success() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        runtime::set_strict_offline_active(false);
        let (base, mock) = spawn_oauth_mock().await;
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: format!("{base}/oauth/authorize"),
            token_url: format!("{base}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base}/codex"),
        };
        let dest = host_port(&base);
        let (started, _, _cancel) = start_login(&state, cfg.clone(), None).await.unwrap();
        let state_param = Url::parse(&started.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let callback = format!(
            "http://localhost:1455/auth/callback?code={}&state={}",
            "auth-code-1", state_param
        );
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        runtime::set_strict_offline_active(false);
        let err = complete_login_url(&state, &started.login_id, &callback)
            .await
            .unwrap_err();
        assert!(err.message.contains("离线"));
        assert_eq!(mock.token_calls.load(Ordering::SeqCst), 0);
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let blocked = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "blocked_offline")
                .expect("login blocked audit");
            assert_eq!(blocked.destination, dest);
            assert_eq!(blocked.request_id.as_deref(), Some(started.login_id.as_str()));
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }
        let provider = complete_login_url(&state, &started.login_id, &callback)
            .await
            .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let allowed_oauth = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "allowed")
                .expect("login allowed audit");
            assert_eq!(allowed_oauth.destination, dest);
            assert!(allowed_oauth.bytes > 0);
            let failed_models = logs
                .iter()
                .find(|l| l.category == "model" && l.outcome == "error")
                .expect("list_models failure audit");
            assert_eq!(failed_models.destination, dest);
            assert_eq!(failed_models.bytes, 0);
        }
        let _ = provider;

        // Success path of list_models is audited with serialized model bytes.
        let models_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = models_hits.clone();
        let id_jwt = fake_jwt(json!({
            "email": "codex@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "plus",
                "chatgpt_account_id": "acct_success"
            }
        }));
        let app = Router::new()
            .route(
                "/oauth/token",
                post({
                    let id_jwt = id_jwt.clone();
                    move || {
                        let id_jwt = id_jwt.clone();
                        async move {
                            axum::Json(json!({
                                "access_token": "initial-access",
                                "refresh_token": "initial-refresh",
                                "id_token": id_jwt,
                                "expires_in": 3600
                            }))
                        }
                    }
                }),
            )
            .route(
                "/codex/models",
                get(move || {
                    let hits = hits_clone.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        axum::Json(json!({
                            "models": [{"slug": "gpt-5.4", "display_name": "GPT 5.4"}]
                        }))
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base2 = format!("http://{addr}");
        let cfg2 = CodexOAuthConfig {
            authorize_url: format!("{base2}/oauth/authorize"),
            token_url: format!("{base2}/oauth/token"),
            client_id: "test-client".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            codex_base_url: format!("{base2}/codex"),
        };
        let state2 = test_state();
        let (started2, _, _) = start_login(&state2, cfg2.clone(), None).await.unwrap();
        let state_param2 = Url::parse(&started2.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let provider2 = complete_login_url(
            &state2,
            &started2.login_id,
            &format!(
                "http://localhost:1455/auth/callback?code=ok&state={state_param2}"
            ),
        )
        .await
        .unwrap();
        assert_eq!(models_hits.load(Ordering::SeqCst), 1);
        {
            let conn = lock_db(&state2).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let ok_models = logs
                .iter()
                .find(|l| l.category == "model" && l.outcome == "allowed")
                .expect("list_models success audit");
            assert_eq!(ok_models.destination, addr.to_string());
            assert!(ok_models.bytes > 0);
            let models = repo::model::list_for_provider(&conn, &provider2.id).unwrap();
            assert!(models.iter().any(|m| m.remote_id == "gpt-5.4"));
        }
        server.abort();
    }

    fn state_param_of(started: &CodexAuthStart) -> String {
        Url::parse(&started.auth_url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned()
    }

    async fn spawn_raw_http_once(response: Vec<u8>, hold_open_ms: u64) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(&response).await;
                let _ = stream.flush().await;
                if hold_open_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(hold_open_ms)).await;
                }
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn pure_helpers_cover_errors_fallbacks_and_callback_query_edges() {
        let bad_cfg = CodexOAuthConfig {
            authorize_url: "not a url".to_owned(),
            ..CodexOAuthConfig::default()
        };
        let err = build_authorize_url(&bad_cfg, "challenge", "state").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("invalid authorize URL"));

        let access = fake_jwt(json!({
            "email": "access@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "team",
                "chatgpt_account_id": "acct_access"
            }
        }));
        let meta = extract_account_meta(Some(&access), None, None, 100);
        assert_eq!(meta.email.as_deref(), Some("access@example.com"));
        assert_eq!(meta.plan_type.as_deref(), Some("team"));
        assert_eq!(meta.account_id.as_deref(), Some("acct_access"));
        assert_eq!(meta.expires_at, None);

        let id_claims_missing = fake_jwt(json!({"email": "id@example.com"}));
        let meta2 = extract_account_meta(Some(&access), Some(&id_claims_missing), Some(5), 100);
        assert_eq!(meta2.email.as_deref(), Some("id@example.com"));
        assert_eq!(meta2.plan_type.as_deref(), Some("team"));
        assert_eq!(meta2.account_id.as_deref(), Some("acct_access"));
        assert_eq!(meta2.expires_at, Some(5_100));

        let bad_meta = extract_account_meta(Some("bad.token"), Some("also.bad"), None, 100);
        assert_eq!(bad_meta.email, None);
        assert_eq!(bad_meta.plan_type, None);
        assert_eq!(bad_meta.account_id, None);
        assert_eq!(bad_meta.expires_at, None);
        assert!(decode_jwt_claims("only-one-part").is_none());
        assert!(decode_jwt_claims("a.!!!.c").is_none());

        let e = oauth_http_error(401, r#"{"error_description":"bad description"}"#);
        assert_eq!(e.kind, ErrorKind::Auth);
        assert!(e.message.contains("OAuth HTTP 401: bad description"));
        let e = oauth_http_error(429, r#"{"error":"slow down"}"#);
        assert_eq!(e.kind, ErrorKind::RateLimit);
        assert!(e.message.contains("OAuth HTTP 429: slow down"));
        let e = oauth_http_error(500, "  plain failure  ");
        assert_eq!(e.kind, ErrorKind::Provider);
        assert!(e.message.contains("OAuth HTTP 500: plain failure"));
        let e = oauth_http_error(403, "");
        assert_eq!(e.kind, ErrorKind::Auth);
        assert_eq!(e.message, "OAuth HTTP 403");
        let e = oauth_http_error(418, r#"{"error":123}"#);
        assert_eq!(e.kind, ErrorKind::Provider);
        assert!(e.message.contains(r#"{"error":123}"#));

        let err = parse_callback_query("::bad").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("invalid callback URL"));
        let err = parse_callback_query(
            "http://localhost/cb?error=access_denied&error_description=user%20denied",
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert_eq!(err.message, "OAuth error: access_denied: user denied");
        let err = parse_callback_query("http://localhost/cb?error=access_denied").unwrap_err();
        assert_eq!(err.message, "OAuth error: access_denied");
        let err =
            parse_callback_query("http://localhost/cb?error=access_denied&error_description=")
                .unwrap_err();
        assert_eq!(err.message, "OAuth error: access_denied");
        let (code, state, desc) =
            parse_callback_query("http://localhost/cb?code=c1&state=s1&ignored=1").unwrap();
        assert_eq!(code.as_deref(), Some("c1"));
        assert_eq!(state.as_deref(), Some("s1"));
        assert_eq!(desc, None);

        assert_eq!(loopback_port("http://localhost:9999/cb"), 9999);
        assert_eq!(loopback_port("not a url"), 1455);
        assert_eq!(loopback_port("http://localhost/cb"), 1455);
    }

    #[tokio::test]
    async fn post_token_form_covers_network_read_http_and_json_errors() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Connection refused -> request error.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        let err = post_token_form(
            &client,
            &format!("http://{closed_addr}/oauth/token"),
            &[("grant_type", "authorization_code")],
            &CancellationToken::new(),
        )
        .await
        .err()
        .expect("connection must fail");
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("OAuth request failed"));

        // Response read error: truncated body vs Content-Length.
        let truncated = spawn_raw_http_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort".to_vec(),
            0,
        )
        .await;
        let err = post_token_form(
            &client,
            &format!("{truncated}/oauth/token"),
            &[("a", "b")],
            &CancellationToken::new(),
        )
        .await
        .err()
        .expect("truncated response must fail");
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("OAuth response read failed"));

        // Response read cancellation after headers arrive.
        let stalled = spawn_raw_http_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n".to_vec(),
            600,
        )
        .await;
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel_clone.cancel();
        });
        let err = post_token_form(
            &client,
            &format!("{stalled}/oauth/token"),
            &[("a", "b")],
            &cancel,
        )
        .await
        .err()
        .expect("cancelled read must fail");
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("OAuth response read cancelled"));

        // HTTP error status maps via oauth_http_error.
        let app = Router::new().route(
            "/oauth/token",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    axum::Json(json!({"error": "rate limited"})),
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let err = post_token_form(
            &client,
            &format!("http://{addr}/oauth/token"),
            &[("a", "b")],
            &CancellationToken::new(),
        )
        .await
        .err()
        .expect("429 must fail");
        assert_eq!(err.kind, ErrorKind::RateLimit);
        assert!(err.message.contains("OAuth HTTP 429: rate limited"));

        // Invalid JSON on 200.
        let bad_json = Router::new().route(
            "/oauth/token",
            post(|| async { (StatusCode::OK, "not-json-at-all") }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, bad_json).await;
        });
        let err = post_token_form(
            &client,
            &format!("http://{addr}/oauth/token"),
            &[("a", "b")],
            &CancellationToken::new(),
        )
        .await
        .err()
        .expect("bad json must fail");
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("invalid OAuth token JSON"));

        // Minimal valid JSON response succeeds and reports byte counts.
        let ok_json = Router::new().route(
            "/oauth/token",
            post(|| async { axum::Json(json!({"access_token": "a-token"})) }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, ok_json).await;
        });
        let result = post_token_form(
            &client,
            &format!("http://{addr}/oauth/token"),
            &[("a", "b")],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(result.tokens.access_token, "a-token");
        assert!(result.request_bytes > 0);
        assert!(result.response_bytes > 0);
    }

    #[test]
    fn persist_codex_login_existing_provider_fallbacks_and_credential_failures() {
        use crate::contract::CredentialStore;
        use std::sync::atomic::AtomicUsize;

        struct FailSecondSet {
            inner: InMemoryCredentialStore,
            calls: AtomicUsize,
        }
        impl CredentialStore for FailSecondSet {
            fn set(&self, key: &str, secret: &str) -> AppResult<()> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 1 {
                    return Err(AppError::internal("refresh credential write failed"));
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

        let state = test_state();
        let existing = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Existing Codex".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: "http://127.0.0.1/codex".into(),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            repo::provider::set_account_meta(
                &conn,
                &p.id,
                Some(&AccountMeta {
                    email: Some("old@example.com".into()),
                    plan_type: Some("plus".into()),
                    account_id: Some("old-acct".into()),
                    expires_at: Some(1),
                }),
            )
            .unwrap()
        };
        let updated = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            Some(&existing.id),
            TokenResponse {
                access_token: "plain-access".into(),
                refresh_token: Some("plain-refresh".into()),
                id_token: None,
                expires_in: Some(3600),
            },
        )
        .unwrap();
        assert_eq!(updated.id, existing.id);
        assert_eq!(
            updated.account_meta.as_ref().and_then(|m| m.account_id.as_deref()),
            None
        );

        // Different non-empty account id updates metadata without clearing cache fallback.
        let new_id_jwt = fake_jwt(json!({
            "email": "new@example.com",
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "pro",
                "chatgpt_account_id": "new-acct"
            }
        }));
        let updated2 = persist_codex_login(
            &state,
            &CodexOAuthConfig::default(),
            Some(&existing.id),
            TokenResponse {
                access_token: "plain-access-2".into(),
                refresh_token: None,
                id_token: Some(new_id_jwt),
                expires_in: None,
            },
        )
        .unwrap();
        assert_eq!(
            updated2
                .account_meta
                .as_ref()
                .and_then(|m| m.account_id.as_deref()),
            Some("new-acct")
        );

        // Refresh write failure for a newly created provider cleans both credentials and provider.
        let state_new = AppState::new(
            repo::test_conn(),
            Arc::new(FailSecondSet {
                inner: InMemoryCredentialStore::new(),
                calls: AtomicUsize::new(0),
            }),
        );
        let err = persist_codex_login(
            &state_new,
            &CodexOAuthConfig::default(),
            None,
            TokenResponse {
                access_token: "new-access".into(),
                refresh_token: Some("new-refresh".into()),
                id_token: None,
                expires_in: Some(3600),
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("refresh credential write failed"));
        assert!(repo::provider::list(&lock_db(&state_new).unwrap())
            .unwrap()
            .is_empty());
        assert_eq!(
            state_new
                .creds
                .get(&codex_access_key("any"))
                .unwrap(),
            None
        );

        // Refresh write failure for an existing provider returns error but leaves provider.
        let state_existing = AppState::new(
            repo::test_conn(),
            Arc::new(FailSecondSet {
                inner: InMemoryCredentialStore::new(),
                calls: AtomicUsize::new(0),
            }),
        );
        let target = {
            let conn = lock_db(&state_existing).unwrap();
            repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Existing".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: "http://127.0.0.1/codex".into(),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap()
        };
        let err = persist_codex_login(
            &state_existing,
            &CodexOAuthConfig::default(),
            Some(&target.id),
            TokenResponse {
                access_token: "a".into(),
                refresh_token: Some("r".into()),
                id_token: None,
                expires_in: None,
            },
        )
        .unwrap_err();
        assert!(err.message.contains("refresh credential write failed"));
        assert_eq!(
            repo::provider::list(&lock_db(&state_existing).unwrap())
                .unwrap()
                .len(),
            1
        );

        // Access-token write failure on an existing provider returns without deleting it.
        let state_existing_access_fail = AppState::new(
            repo::test_conn(),
            Arc::new(FailSecondSet {
                inner: InMemoryCredentialStore::new(),
                calls: AtomicUsize::new(1),
            }),
        );
        let target2 = {
            let conn = lock_db(&state_existing_access_fail).unwrap();
            repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Existing2".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: "http://127.0.0.1/codex".into(),
                    preset_id: Some("openai-codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap()
        };
        let err = persist_codex_login(
            &state_existing_access_fail,
            &CodexOAuthConfig::default(),
            Some(&target2.id),
            TokenResponse {
                access_token: "a".into(),
                refresh_token: None,
                id_token: None,
                expires_in: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert_eq!(
            repo::provider::list(&lock_db(&state_existing_access_fail).unwrap())
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn login_cancel_idempotent_completion_and_manual_edge_errors() {
        let state = test_state();
        let cfg = CodexOAuthConfig {
            authorize_url: "http://127.0.0.1/oauth/authorize".into(),
            token_url: "http://127.0.0.1/oauth/token".into(),
            codex_base_url: "http://127.0.0.1/codex".into(),
            ..CodexOAuthConfig::default()
        };

        assert!(complete_login_url(&state, "missing", "http://localhost/cb")
            .await
            .unwrap_err()
            .message
            .contains("login session not found"));
        assert!(cancel_login(&state, "missing")
            .unwrap_err()
            .message
            .contains("login session not found"));
        assert!(login_status(&state, "missing")
            .unwrap_err()
            .message
            .contains("login session not found"));

        let (started, _listener, _cancel) = start_login(&state, cfg.clone(), None).await.unwrap();
        cancel_login(&state, &started.login_id).unwrap();
        cancel_login(&state, &started.login_id).unwrap();
        assert_eq!(
            login_status(&state, &started.login_id).unwrap().state,
            CodexAuthState::Cancelled
        );
        let err = complete_login_url(&state, &started.login_id, "http://localhost/cb")
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("login was cancelled"));

        // Bad callback URL marks the pending login failed.
        let (started_bad, _listener, _cancel) =
            start_login(&state, cfg.clone(), None).await.unwrap();
        let err = complete_login_url(&state, &started_bad.login_id, "::bad")
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        let status = login_status(&state, &started_bad.login_id).unwrap();
        assert_eq!(status.state, CodexAuthState::Failed);
        assert!(status.error.unwrap().message.contains("invalid callback URL"));

        // Matching state but missing code marks failed.
        let (started_no_code, _listener, _cancel) =
            start_login(&state, cfg.clone(), None).await.unwrap();
        let state_param = state_param_of(&started_no_code);
        let err = complete_login_url(
            &state,
            &started_no_code.login_id,
            &format!("http://localhost:1455/auth/callback?state={state_param}"),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("missing authorization code"));
        let status = login_status(&state, &started_no_code.login_id).unwrap();
        assert_eq!(status.state, CodexAuthState::Failed);

        // Invalid authorize URL fails start_login.
        let bad_cfg = CodexOAuthConfig {
            authorize_url: "not a url".into(),
            ..cfg.clone()
        };
        let err = start_login(&state, bad_cfg, None).await.unwrap_err();
        assert!(err.message.contains("invalid authorize URL"));
    }

    #[tokio::test]
    async fn login_exchange_error_cancel_idempotent_provider_and_model_cancel_paths() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        runtime::set_strict_offline_active(false);

        // Token endpoint returns HTTP error -> audited error, login failed.
        let err_app = Router::new().route(
            "/oauth/token",
            post(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({"error_description": "bad grant"})),
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let err_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, err_app).await;
        });
        let err_base = format!("http://{err_addr}");
        let err_cfg = CodexOAuthConfig {
            authorize_url: format!("{err_base}/oauth/authorize"),
            token_url: format!("{err_base}/oauth/token"),
            codex_base_url: format!("{err_base}/codex"),
            ..CodexOAuthConfig::default()
        };
        let state = test_state();
        let (started, _l, _c) = start_login(&state, err_cfg, None).await.unwrap();
        let sp = state_param_of(&started);
        let err = complete_login_url(
            &state,
            &started.login_id,
            &format!("http://localhost:1455/auth/callback?code=c&state={sp}"),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert!(err.message.contains("OAuth HTTP 400: bad grant"));
        assert_eq!(
            login_status(&state, &started.login_id).unwrap().state,
            CodexAuthState::Failed
        );
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let failed = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "error")
                .expect("exchange error audit");
            assert_eq!(failed.destination, host_port(&err_base));
        }

        // Cancelling during exchange records cancelled audit and fails login.
        let slow_tok_app = Router::new().route(
            "/oauth/token",
            post(|| async {
                tokio::time::sleep(Duration::from_millis(800)).await;
                axum::Json(json!({"access_token": "late"}))
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, slow_tok_app).await;
        });
        let slow_cfg = CodexOAuthConfig {
            authorize_url: format!("http://{slow_addr}/oauth/authorize"),
            token_url: format!("http://{slow_addr}/oauth/token"),
            codex_base_url: format!("http://{slow_addr}/codex"),
            ..CodexOAuthConfig::default()
        };
        let (started, _l, _c) = start_login(&state, slow_cfg, None).await.unwrap();
        let sp = state_param_of(&started);
        let st = state.clone();
        let lid = started.login_id.clone();
        let handle = tokio::spawn(async move {
            complete_login_url(
                &st,
                &lid,
                &format!("http://localhost:1455/auth/callback?code=c&state={sp}"),
            )
            .await
        });
        let prefix = format!("codex-login:{}:", started.login_id);
        {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            loop {
                let found = state
                    .inflight
                    .lock()
                    .unwrap()
                    .keys()
                    .any(|k| k.starts_with(&prefix));
                if found {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    panic!("exchange inflight token was not registered");
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        cancel_login(&state, &started.login_id).unwrap();
        let err = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("cancelled exchange must finish")
            .unwrap()
            .unwrap_err();
        assert!(err.message.to_ascii_lowercase().contains("cancel"));
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let cancelled = logs
                .iter()
                .find(|l| l.category == "oauth" && l.outcome == "cancelled")
                .expect("exchange cancelled audit");
            assert_eq!(cancelled.destination, slow_addr.to_string());
        }

        // Successful login with an existing target provider + models skips remote sync,
        // and a repeated completion returns the stored provider idempotently.
        let (mock_base, mock) = spawn_oauth_mock().await;
        let success_cfg = CodexOAuthConfig {
            authorize_url: format!("{mock_base}/oauth/authorize"),
            token_url: format!("{mock_base}/oauth/token"),
            codex_base_url: format!("{mock_base}/codex"),
            ..CodexOAuthConfig::default()
        };
        let existing = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Target".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: format!("{mock_base}/codex"),
                    preset_id: None,
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            repo::model::add(&conn, &p.id, "existing-model", "Existing").unwrap();
            p
        };
        let (started, _l, _c) = start_login(&state, success_cfg.clone(), Some(existing.id.clone()))
            .await
            .unwrap();
        let sp = state_param_of(&started);
        let cb = format!("http://localhost:1455/auth/callback?code=ok&state={sp}");
        let provider = complete_login_url(&state, &started.login_id, &cb)
            .await
            .unwrap();
        assert_eq!(provider.id, existing.id);
        assert_eq!(mock.token_calls.load(Ordering::SeqCst), 1);
        let again = complete_login_url(&state, &started.login_id, &cb)
            .await
            .unwrap();
        assert_eq!(again.id, provider.id);

        // Persist failure during login marks login failed.
        struct AlwaysFail;
        impl crate::contract::CredentialStore for AlwaysFail {
            fn set(&self, _k: &str, _s: &str) -> AppResult<()> {
                Err(AppError::internal("credential write blocked"))
            }
            fn get(&self, _k: &str) -> AppResult<Option<String>> {
                Ok(None)
            }
            fn delete(&self, _k: &str) -> AppResult<()> {
                Ok(())
            }
        }
        let state_fail = AppState::new(repo::test_conn(), Arc::new(AlwaysFail));
        let (started_fail, _l, _c) = start_login(&state_fail, success_cfg.clone(), None)
            .await
            .unwrap();
        let sp = state_param_of(&started_fail);
        let err = complete_login_url(
            &state_fail,
            &started_fail.login_id,
            &format!("http://localhost:1455/auth/callback?code=ok&state={sp}"),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert_eq!(
            login_status(&state_fail, &started_fail.login_id)
                .unwrap()
                .state,
            CodexAuthState::Failed
        );

        // Cancelling model list sync audits cancelled but completes login.
        let slow_models_app = Router::new()
            .route(
                "/oauth/token",
                post(|| async {
                    let id_jwt = fake_jwt(json!({
                        "email": "codex@example.com",
                        "https://api.openai.com/auth": {
                            "chatgpt_plan_type": "plus",
                            "chatgpt_account_id": "acct_model_cancel"
                        }
                    }));
                    axum::Json(json!({
                        "access_token": "access",
                        "refresh_token": "refresh",
                        "id_token": id_jwt,
                        "expires_in": 3600
                    }))
                }),
            )
            .route(
                "/codex/models",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    axum::Json(json!({"models": []}))
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model_cancel_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, slow_models_app).await;
        });
        let model_cancel_cfg = CodexOAuthConfig {
            authorize_url: format!("http://{model_cancel_addr}/oauth/authorize"),
            token_url: format!("http://{model_cancel_addr}/oauth/token"),
            codex_base_url: format!("http://{model_cancel_addr}/codex"),
            ..CodexOAuthConfig::default()
        };
        let state_model = test_state();
        let (started_m, _l, _c) = start_login(&state_model, model_cancel_cfg, None)
            .await
            .unwrap();
        let sp = state_param_of(&started_m);
        let st = state_model.clone();
        let lid = started_m.login_id.clone();
        let handle = tokio::spawn(async move {
            complete_login_url(
                &st,
                &lid,
                &format!("http://localhost:1455/auth/callback?code=ok&state={sp}"),
            )
            .await
        });
        let model_prefix = format!("codex-models:{}:", started_m.login_id);
        {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            loop {
                let found = state_model
                    .inflight
                    .lock()
                    .unwrap()
                    .keys()
                    .any(|k| k.starts_with(&model_prefix));
                if found {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    panic!("model list inflight token was not registered");
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        cancel_login(&state_model, &started_m.login_id).unwrap();
        let provider_m = tokio::time::timeout(Duration::from_secs(3), handle)
            .await
            .expect("cancelled model list must finish")
            .unwrap()
            .unwrap();
        assert_eq!(provider_m.auth_mode, AuthMode::CodexOAuth);
        {
            let conn = lock_db(&state_model).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            let cancelled = logs
                .iter()
                .find(|l| l.category == "model" && l.outcome == "cancelled")
                .expect("model cancelled audit");
            assert_eq!(cancelled.destination, host_port(&format!("http://{model_cancel_addr}")));
        }
    }

    #[tokio::test]
    async fn refresh_meta_fallback_without_refresh_token_and_poisoned_locks() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        runtime::set_strict_offline_active(false);

        // Refresh response lacking id_token/refresh_token retains previous metadata fields.
        let app = Router::new().route(
            "/oauth/token",
            post(|| async { axum::Json(json!({"access_token": "fresh-no-claims"})) }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let cfg = CodexOAuthConfig {
            token_url: format!("http://{addr}/oauth/token"),
            ..CodexOAuthConfig::default()
        };
        let state = test_state();
        let provider = {
            let conn = lock_db(&state).unwrap();
            let p = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Merge".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: "http://127.0.0.1/codex".into(),
                    preset_id: None,
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap();
            repo::provider::set_account_meta(
                &conn,
                &p.id,
                Some(&AccountMeta {
                    email: Some("keep@example.com".into()),
                    plan_type: Some("plus".into()),
                    account_id: Some("keep-acct".into()),
                    expires_at: Some(123),
                }),
            )
            .unwrap()
        };
        state.creds.set(&codex_refresh_key(&provider.id), "refresh").unwrap();
        let (token, account) = ensure_valid_codex_token(&state, &cfg, &provider.id, true)
            .await
            .unwrap();
        assert_eq!(token, "fresh-no-claims");
        assert_eq!(account.as_deref(), Some("keep-acct"));
        let rec = repo::provider::get(&lock_db(&state).unwrap(), &provider.id).unwrap();
        let meta = rec.account_meta.unwrap();
        assert_eq!(meta.email.as_deref(), Some("keep@example.com"));
        assert_eq!(meta.plan_type.as_deref(), Some("plus"));
        assert_eq!(meta.expires_at, Some(123));
        // Refresh token was not overwritten by absent response field.
        assert_eq!(
            state.creds.get(&codex_refresh_key(&provider.id)).unwrap().as_deref(),
            Some("refresh")
        );

        // Poisoned DB lock reports internal error from lock_db.
        let poisoned_db_state = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned_db_state.db.lock().unwrap();
            panic!("poison db lock");
        }));
        let err = lock_db(&poisoned_db_state).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("database lock poisoned"));

        // Poisoned codex_logins lock errors for status/start/cancel/complete.
        let poisoned_logins_state = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned_logins_state.codex_logins.lock().unwrap();
            panic!("poison logins lock");
        }));
        assert!(login_status(&poisoned_logins_state, "id")
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));
        assert!(cancel_login(&poisoned_logins_state, "id")
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));
        assert!(start_login(&poisoned_logins_state, cfg.clone(), None)
            .await
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));
        assert!(complete_login_url(&poisoned_logins_state, "id", "http://localhost/cb")
            .await
            .unwrap_err()
            .message
            .contains("codex_logins lock poisoned"));

        // Poisoned refresh_locks lock errors before token lookup.
        let poisoned_refresh_state = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned_refresh_state.refresh_locks.lock().unwrap();
            panic!("poison refresh locks");
        }));
        let err = ensure_valid_codex_token(&poisoned_refresh_state, &cfg, "pid", true)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("refresh_locks poisoned"));

        // InflightCleanup tolerates a poisoned inflight lock.
        let poisoned_inflight_state = test_state();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned_inflight_state.inflight.lock().unwrap();
            panic!("poison inflight lock");
        }));
        let guard = InflightCleanup {
            state: &poisoned_inflight_state,
            key: "k".into(),
        };
        drop(guard);
    }

    #[tokio::test]
    async fn loopback_listener_handles_dropped_connection_404_and_failed_callback() {
        let cfg = CodexOAuthConfig {
            authorize_url: "http://127.0.0.1/oauth/authorize".into(),
            token_url: "http://127.0.0.1/oauth/token".into(),
            codex_base_url: "http://127.0.0.1/codex".into(),
            redirect_uri: "http://127.0.0.1:0/auth/callback".into(),
            ..CodexOAuthConfig::default()
        };
        let state = test_state();
        let (started, listener, cancel) = start_login(&state, cfg, None).await.unwrap();
        let listener = listener.unwrap();
        let addr = listener.local_addr().unwrap();
        let st = state.clone();
        let lid = started.login_id.clone();
        tokio::spawn(async move {
            run_loopback_listener(listener, &st, lid, cancel).await;
        });

        // Zero-byte connection loops without crashing.
        let _ = tokio::net::TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;

        // Non-callback path gets 404 response.
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("404 Not Found"));
        assert!(text.contains("Not Found"));

        // Callback with wrong state gets 400 failure HTML and stops listener.
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /auth/callback?code=x&state=wrong HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("400 Bad Request"));
        assert!(text.contains("登录失败"));
    }

    #[test]
    fn mark_login_failed_ignores_unknown_and_non_pending_sessions() {
        let state = test_state();
        mark_login_failed(&state, "missing", AppError::internal("x"));
        let mut pending = PendingLogin {
            login_id: "done".into(),
            provider_id: None,
            state_param: "s".into(),
            code_verifier: "v".into(),
            redirect_uri: "http://localhost".into(),
            status: CodexAuthState::Succeeded,
            provider: None,
            error: None,
            cancel: CancellationToken::new(),
            config: CodexOAuthConfig::default(),
        };
        pending.status = CodexAuthState::Succeeded;
        state
            .codex_logins
            .lock()
            .unwrap()
            .insert("done".into(), pending);
        mark_login_failed(&state, "done", AppError::internal("ignored"));
        let status = login_status(&state, "done").unwrap();
        assert_eq!(status.state, CodexAuthState::Succeeded);
        assert!(status.error.is_none());
    }

}
