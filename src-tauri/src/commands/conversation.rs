//! Conversation and message commands.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, Conversation, Message};
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn conversation_list(state: State<'_, AppState>) -> AppResult<Vec<Conversation>> {
    Err(AppError::not_implemented())
}

/// `title` defaults to "New chat" when omitted or blank.
#[tauri::command]
pub fn conversation_create(state: State<'_, AppState>, title: Option<String>) -> AppResult<Conversation> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn conversation_rename(state: State<'_, AppState>, id: String, title: String) -> AppResult<Conversation> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn conversation_delete(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Err(AppError::not_implemented())
}

#[tauri::command]
pub fn message_list(state: State<'_, AppState>, conversation_id: String) -> AppResult<Vec<Message>> {
    Err(AppError::not_implemented())
}
