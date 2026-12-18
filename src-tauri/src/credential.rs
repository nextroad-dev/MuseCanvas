//! Windows Credential Manager storage for provider API keys (via `keyring`).
//! Entries: service = [`KeyringCredentialStore::service`], user = provider id.
//! Secrets never appear in error messages.

use crate::contract::{AppError, AppResult, CredentialStore};
use keyring::Entry;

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

    fn entry(&self, provider_id: &str) -> AppResult<Entry> {
        Entry::new(&self.service, provider_id).map_err(map_err)
    }
}

fn map_err(e: keyring::Error) -> AppError {
    AppError::internal(format!("credential store: {e}"))
}

impl CredentialStore for KeyringCredentialStore {
    fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
        self.entry(provider_id)?.set_password(secret).map_err(map_err)
    }

    fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
        match self.entry(provider_id)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }

    fn delete(&self, provider_id: &str) -> AppResult<()> {
        match self.entry(provider_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the real Windows Credential Manager; run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "uses the OS credential store"]
    fn keyring_roundtrip() {
        let store = KeyringCredentialStore::new("MuseCanvas-test");
        let id = format!("test-{}", crate::repo::new_id());
        assert_eq!(store.get(&id).unwrap(), None);
        store.set(&id, "sk-one").unwrap();
        assert_eq!(store.get(&id).unwrap().as_deref(), Some("sk-one"));
        store.set(&id, "sk-two").unwrap();
        assert_eq!(store.get(&id).unwrap().as_deref(), Some("sk-two"));
        store.delete(&id).unwrap();
        store.delete(&id).unwrap();
        assert_eq!(store.get(&id).unwrap(), None);
    }
}
