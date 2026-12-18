//! `messages` table. `usage` and `error` columns hold JSON of `Usage` / `AppError`.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, Message, MessageRole, MessageStatus, Usage};
use rusqlite::Connection;

/// Messages of a conversation in chronological order (`created_at`, then `id`).
pub fn list(conn: &Connection, conversation_id: &str) -> AppResult<Vec<Message>> {
    Err(AppError::not_implemented())
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Message> {
    Err(AppError::not_implemented())
}

/// Inserts a new message with a fresh id and `created_at = now`.
pub fn insert(
    conn: &Connection,
    conversation_id: &str,
    role: MessageRole,
    content: &str,
    status: MessageStatus,
    model_id: Option<&str>,
) -> AppResult<Message> {
    Err(AppError::not_implemented())
}

/// Replaces the content (used for throttled streaming writes).
pub fn update_content(conn: &Connection, id: &str, content: &str, status: MessageStatus) -> AppResult<()> {
    Err(AppError::not_implemented())
}

/// Final write when a stream ends: status plus optional usage / error.
pub fn finish(
    conn: &Connection,
    id: &str,
    status: MessageStatus,
    usage: Option<&Usage>,
    error: Option<&AppError>,
) -> AppResult<()> {
    Err(AppError::not_implemented())
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    Err(AppError::not_implemented())
}
