//! Chat commands. Streaming happens on a spawned task; the command returns ids
//! immediately and events flow over `on_event`.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, ChatEvent, ChatSendResult};
use crate::AppState;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};

/// Inserts the user message (`done`) and an empty assistant message (`pending`),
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
    Err(AppError::not_implemented())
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
    Err(AppError::not_implemented())
}

/// Cancels an in-flight request; unknown ids are a no-op.
#[tauri::command]
pub async fn chat_cancel(state: State<'_, AppState>, request_id: String) -> AppResult<()> {
    Err(AppError::not_implemented())
}
