//! `conversations` table.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, Conversation};
use rusqlite::Connection;

/// All conversations, most recently updated first.
pub fn list(conn: &Connection) -> AppResult<Vec<Conversation>> {
    Err(AppError::not_implemented())
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Conversation> {
    Err(AppError::not_implemented())
}

pub fn create(conn: &Connection, title: &str) -> AppResult<Conversation> {
    Err(AppError::not_implemented())
}

pub fn rename(conn: &Connection, id: &str, title: &str) -> AppResult<Conversation> {
    Err(AppError::not_implemented())
}

/// Deletes the conversation and (by cascade) its messages.
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    Err(AppError::not_implemented())
}

/// Sets `updated_at` to now.
pub fn touch(conn: &Connection, id: &str) -> AppResult<()> {
    Err(AppError::not_implemented())
}
