//! `providers` table. Never stores API keys (see `CredentialStore`).
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, NewProvider, ProviderPatch, ProviderRecord};
use rusqlite::Connection;

/// All providers, oldest first.
pub fn list(conn: &Connection) -> AppResult<Vec<ProviderRecord>> {
    Err(AppError::not_implemented())
}

pub fn get(conn: &Connection, id: &str) -> AppResult<ProviderRecord> {
    Err(AppError::not_implemented())
}

/// Inserts the provider row; `input.api_key` is ignored here (commands store it).
pub fn create(conn: &Connection, input: &NewProvider) -> AppResult<ProviderRecord> {
    Err(AppError::not_implemented())
}

pub fn update(conn: &Connection, id: &str, patch: &ProviderPatch) -> AppResult<ProviderRecord> {
    Err(AppError::not_implemented())
}

/// Deletes the provider and (by cascade) its models.
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    Err(AppError::not_implemented())
}
