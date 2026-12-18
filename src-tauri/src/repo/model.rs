//! `models` table.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, Model};
use rusqlite::Connection;

pub fn list_for_provider(conn: &Connection, provider_id: &str) -> AppResult<Vec<Model>> {
    Err(AppError::not_implemented())
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Model> {
    Err(AppError::not_implemented())
}

/// Adds a model; `(provider_id, remote_id)` is unique, a duplicate returns `Invalid`.
pub fn add(conn: &Connection, provider_id: &str, remote_id: &str, name: &str) -> AppResult<Model> {
    Err(AppError::not_implemented())
}

pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    Err(AppError::not_implemented())
}
