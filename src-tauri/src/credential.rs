//! OS credential storage for provider API keys and OAuth tokens (via `keyring`).
//! Entries: service = [`KeyringCredentialStore::service`], user = key id.
//! Secrets never appear in error messages.
//!
//! Windows `CredWriteW` enforces a ~2560-byte limit per entry, so [`ChunkedStore`]
//! transparently splits secrets larger than [`CHUNK_LIMIT`] bytes across
//! `{key}#0`, `{key}#1`, ... with a `"{CHUNK_PREFIX}{N}"` header at `{key}`.

use crate::contract::{AppError, AppResult, CredentialStore};
use keyring::Entry;

pub const CHUNK_LIMIT: usize = 1800;
const CHUNK_PREFIX: &str = "__mc_chunked__:";

fn chunk_key(key: &str, index: usize) -> String {
    format!("{key}#{index}")
}

fn parse_chunk_count(header: &str) -> Option<usize> {
    header.strip_prefix(CHUNK_PREFIX)?.parse::<usize>().ok()
}

/// Splits `s` into slices of at most `max_bytes` bytes on valid UTF-8 char boundaries.
fn split_utf8_chunks(s: &str, max_bytes: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let mut end = (start + max_bytes).min(s.len());
        while end > start && !s.is_char_boundary(end) {
            end -= 1;
        }
        chunks.push(&s[start..end]);
        start = end;
    }
    chunks
}

/// Transparently chunks secrets exceeding [`CHUNK_LIMIT`] bytes over any [`CredentialStore`].
pub struct ChunkedStore<S: CredentialStore> {
    inner: S,
}

impl<S: CredentialStore> ChunkedStore<S> {
    pub fn new(inner: S) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }

    fn prev_chunk_count(&self, key: &str) -> AppResult<usize> {
        Ok(self
            .inner
            .get(key)?
            .as_deref()
            .and_then(parse_chunk_count)
            .unwrap_or(0))
    }
}

impl<S: CredentialStore> CredentialStore for ChunkedStore<S> {
    fn set(&self, key: &str, secret: &str) -> AppResult<()> {
        let prev_chunks = self.prev_chunk_count(key)?;
        if secret.len() <= CHUNK_LIMIT {
            self.inner.set(key, secret)?;
            for i in 0..prev_chunks {
                self.inner.delete(&chunk_key(key, i))?;
            }
            return Ok(());
        }

        let chunks = split_utf8_chunks(secret, CHUNK_LIMIT);
        for (i, chunk) in chunks.iter().enumerate() {
            self.inner.set(&chunk_key(key, i), chunk)?;
        }
        self.inner.set(key, &format!("{CHUNK_PREFIX}{}", chunks.len()))?;
        for i in chunks.len()..prev_chunks {
            self.inner.delete(&chunk_key(key, i))?;
        }
        Ok(())
    }

    fn get(&self, key: &str) -> AppResult<Option<String>> {
        let Some(val) = self.inner.get(key)? else {
            return Ok(None);
        };
        let Some(rest) = val.strip_prefix(CHUNK_PREFIX) else {
            return Ok(Some(val));
        };
        let count: usize = rest
            .parse()
            .map_err(|_| AppError::internal("credential store: corrupt chunk header"))?;
        let mut out = String::new();
        for i in 0..count {
            let chunk = self
                .inner
                .get(&chunk_key(key, i))?
                .ok_or_else(|| AppError::internal("credential store: missing credential chunk"))?;
            out.push_str(&chunk);
        }
        Ok(Some(out))
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        let prev_chunks = self.prev_chunk_count(key)?;
        for i in 0..prev_chunks {
            self.inner.delete(&chunk_key(key, i))?;
        }
        self.inner.delete(key)
    }
}

struct RawKeyringStore {
    service: String,
}

impl RawKeyringStore {
    fn entry(&self, key: &str) -> AppResult<Entry> {
        Entry::new(&self.service, key).map_err(map_err)
    }
}

impl CredentialStore for RawKeyringStore {
    fn set(&self, key: &str, secret: &str) -> AppResult<()> {
        self.entry(key)?.set_password(secret).map_err(map_err)
    }

    fn get(&self, key: &str) -> AppResult<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }
}

pub struct KeyringCredentialStore {
    store: ChunkedStore<RawKeyringStore>,
}

impl KeyringCredentialStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            store: ChunkedStore::new(RawKeyringStore {
                service: service.into(),
            }),
        }
    }

    pub fn service(&self) -> &str {
        &self.store.inner().service
    }
}

fn map_err(e: keyring::Error) -> AppError {
    AppError::internal(format!("credential store: {e}"))
}

impl CredentialStore for KeyringCredentialStore {
    fn set(&self, provider_id: &str, secret: &str) -> AppResult<()> {
        self.store.set(provider_id, secret)
    }

    fn get(&self, provider_id: &str) -> AppResult<Option<String>> {
        self.store.get(provider_id)
    }

    fn delete(&self, provider_id: &str) -> AppResult<()> {
        self.store.delete(provider_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;

    #[test]
    fn chunked_short_secret_roundtrip() {
        let store = ChunkedStore::new(InMemoryCredentialStore::new());
        store.set("k1", "sk-short").unwrap();
        assert_eq!(store.get("k1").unwrap().as_deref(), Some("sk-short"));
        assert_eq!(store.inner().get("k1").unwrap().as_deref(), Some("sk-short"));
        assert_eq!(store.inner().get("k1#0").unwrap(), None);
    }

    #[test]
    fn chunked_large_utf8_secret_roundtrip() {
        let store = ChunkedStore::new(InMemoryCredentialStore::new());
        // 4-byte emoji repeated 900 times = 3600 bytes (> 3000 bytes, multi-byte UTF-8 boundary check)
        let secret = "🔑".repeat(900);
        assert!(secret.len() > 3000);

        store.set("jwt", &secret).unwrap();
        let header = store.inner().get("jwt").unwrap().unwrap();
        assert!(header.starts_with(CHUNK_PREFIX));
        assert!(store.inner().get("jwt#0").unwrap().is_some());
        assert!(store.inner().get("jwt#1").unwrap().is_some());
        assert_eq!(store.get("jwt").unwrap().as_deref(), Some(secret.as_str()));
    }

    #[test]
    fn chunked_overwrite_long_to_short_and_back_cleans_stale_chunks() {
        let store = ChunkedStore::new(InMemoryCredentialStore::new());
        let long_a = "a".repeat(4000);
        store.set("p", &long_a).unwrap();
        assert!(store.inner().get("p#2").unwrap().is_some());

        // Overwrite with shorter chunked secret (2 chunks instead of 3)
        let long_b = "b".repeat(2000);
        store.set("p", &long_b).unwrap();
        assert_eq!(store.get("p").unwrap().as_deref(), Some(long_b.as_str()));
        assert!(store.inner().get("p#1").unwrap().is_some());
        assert_eq!(store.inner().get("p#2").unwrap(), None);

        // Overwrite with short secret
        store.set("p", "short").unwrap();
        assert_eq!(store.get("p").unwrap().as_deref(), Some("short"));
        assert_eq!(store.inner().get("p#0").unwrap(), None);
        assert_eq!(store.inner().get("p#1").unwrap(), None);
    }

    #[test]
    fn chunked_delete_removes_header_and_all_chunks() {
        let store = ChunkedStore::new(InMemoryCredentialStore::new());
        let secret = "x".repeat(3800);
        store.set("p", &secret).unwrap();
        assert!(store.inner().get("p#0").unwrap().is_some());
        assert!(store.inner().get("p#1").unwrap().is_some());
        assert!(store.inner().get("p#2").unwrap().is_some());

        store.delete("p").unwrap();
        assert_eq!(store.get("p").unwrap(), None);
        assert_eq!(store.inner().get("p").unwrap(), None);
        assert_eq!(store.inner().get("p#0").unwrap(), None);
        assert_eq!(store.inner().get("p#1").unwrap(), None);
        assert_eq!(store.inner().get("p#2").unwrap(), None);
    }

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
