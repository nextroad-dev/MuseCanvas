//! Chat commands. Streaming happens on a spawned task; the command returns ids
//! immediately and events flow over `on_event`. See [`crate::runtime`].

use crate::auth::codex::{self, CodexOAuthConfig};
use crate::contract::{AppError, AppResult, AuthMode, ChatEvent, ChatSendResult};
use crate::provider::{adapter_for, ChatRequest, ProviderAdapter, ProviderConfig};
use crate::runtime::{self, PreparedChat};
use crate::{repo, AppState};
use rusqlite::Connection;
use std::sync::MutexGuard;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

fn lock_db(state: &AppState) -> AppResult<MutexGuard<'_, Connection>> {
    state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))
}

async fn ensure_oauth_if_needed(state: &AppState, model_id: &str) -> AppResult<Option<String>> {
    let oauth_provider_id = {
        let conn = lock_db(state)?;
        let model = repo::model::get(&conn, model_id)?;
        let provider = repo::provider::get(&conn, &model.provider_id)?;
        if provider.auth_mode == AuthMode::CodexOAuth {
            Some(provider.id)
        } else {
            None
        }
    };
    if let Some(ref pid) = oauth_provider_id {
        codex::ensure_valid_codex_token(state, &CodexOAuthConfig::default(), pid, false).await?;
    }
    Ok(oauth_provider_id)
}

/// Inserts the user message (`done`) and an empty assistant message (`streaming`),
/// then streams the reply. `model_id` is the local `models.id`.
#[tauri::command]
pub async fn chat_send(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    model_id: String,
    content: String,
    on_event: Channel<ChatEvent>,
) -> AppResult<ChatSendResult> {
    let oauth_provider_id = ensure_oauth_if_needed(&state, &model_id).await?;
    let (prepared, adapter, config) = {
        let conn = lock_db(&state)?;
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;
        let adapter = adapter_for(target.config.clone(), state.http.clone())?;
        let config = target.config.clone();
        (
            runtime::begin_send(&conn, &conversation_id, &target, &content)?,
            adapter,
            config,
        )
    };
    Ok(start(
        app,
        &state,
        prepared,
        adapter,
        oauth_provider_id.map(|id| (id, config)),
        on_event,
    ))
}

/// Regenerates a failed/cancelled assistant message in place: deletes it, then streams a
/// new assistant reply to the history up to it. `userMessageId` in the result is the
/// existing preceding user message.
#[tauri::command]
pub async fn chat_retry(
    app: AppHandle,
    state: State<'_, AppState>,
    assistant_message_id: String,
    model_id: String,
    on_event: Channel<ChatEvent>,
) -> AppResult<ChatSendResult> {
    let oauth_provider_id = ensure_oauth_if_needed(&state, &model_id).await?;
    let (prepared, adapter, config) = {
        let conn = lock_db(&state)?;
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;
        let adapter = adapter_for(target.config.clone(), state.http.clone())?;
        let config = target.config.clone();
        (
            runtime::begin_retry(&conn, &assistant_message_id, &target)?,
            adapter,
            config,
        )
    };
    Ok(start(
        app,
        &state,
        prepared,
        adapter,
        oauth_provider_id.map(|id| (id, config)),
        on_event,
    ))
}

/// Cancels an in-flight request; unknown ids are a no-op.
#[tauri::command]
pub async fn chat_cancel(state: State<'_, AppState>, request_id: String) -> AppResult<()> {
    let inflight = state
        .inflight
        .lock()
        .map_err(|_| AppError::internal("inflight lock poisoned"))?;
    if let Some(token) = inflight.get(&request_id) {
        token.cancel();
    }
    Ok(())
}

/// Registers a cancel token under a new request id and spawns the stream task.
fn start(
    app: AppHandle,
    state: &AppState,
    prepared: PreparedChat,
    adapter: Box<dyn ProviderAdapter>,
    oauth_ctx: Option<(String, ProviderConfig)>,
    on_event: Channel<ChatEvent>,
) -> ChatSendResult {
    let request_id = repo::new_id();
    let cancel = CancellationToken::new();
    if let Ok(mut inflight) = state.inflight.lock() {
        inflight.insert(request_id.clone(), cancel.clone());
    }
    let assistant_message_id = prepared.assistant_message_id.clone();
    let (result, request) = prepared.into_result(request_id.clone());
    tauri::async_runtime::spawn(stream_task(
        app,
        request_id,
        assistant_message_id,
        request,
        adapter,
        oauth_ctx,
        cancel,
        on_event,
    ));
    result
}

#[allow(clippy::too_many_arguments)]
async fn stream_task(
    app: AppHandle,
    request_id: String,
    assistant_message_id: String,
    request: ChatRequest,
    adapter: Box<dyn ProviderAdapter>,
    oauth_ctx: Option<(String, ProviderConfig)>,
    cancel: CancellationToken,
    on_event: Channel<ChatEvent>,
) {
    let state = app.state::<AppState>();
    let emit = |event: ChatEvent| {
        // The window may be gone; the reply is persisted either way.
        let _ = on_event.send(event);
    };

    if let Some((provider_id, mut cfg)) = oauth_ctx {
        let app_for_refresh = app.clone();
        runtime::run_stream_with_retry(
            &state.db,
            adapter.as_ref(),
            &assistant_message_id,
            request,
            cancel,
            Some(|| async move {
                let state = app_for_refresh.state::<AppState>();
                let (token, account_id) = codex::ensure_valid_codex_token(
                    &state,
                    &CodexOAuthConfig::default(),
                    &provider_id,
                    true,
                )
                .await?;
                cfg.api_key = token;
                cfg.account_id = account_id;
                adapter_for(cfg, state.http.clone())
            }),
            emit,
        )
        .await;
    } else {
        runtime::run_stream(
            &state.db,
            adapter.as_ref(),
            &assistant_message_id,
            request,
            cancel,
            emit,
        )
        .await;
    }

    if let Ok(mut inflight) = state.inflight.lock() {
        inflight.remove(&request_id);
    };
}
