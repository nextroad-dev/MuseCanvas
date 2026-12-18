//! Windows Credential Manager storage for provider API keys (via `keyring`).
//! Entries: service = [`KeyringCredentialStore::service`], user = provider id.
#![allow(dead_code, unused_variables)]

use crate::contract::{AppError, AppResult, CredentialStore};
use keyring as _; // used by the real implementation

pub struct KeyringCredentialStore {
    service: String,
}

impl KeyringCredentialStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }

    pub fn service(&self) -> &str {
        &self.service
    }
}

impl CredentialStore for KeyringCredentialStore {
    fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
        Err(AppError::not_implemented())
    }

    fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
        Err(AppError::not_implemented())
    }

    fn delete(&self, provider_id: &str) -> AppResult<()> {
        Err(AppError::not_implemented())
    }
}
