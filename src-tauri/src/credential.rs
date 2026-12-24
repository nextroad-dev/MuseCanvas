//! OS credential storage for provider API keys and OAuth tokens (via `keyring`).
//! Entries: service = [`KeyringCredentialStore::service`], user = key id.
//! Secrets never appear in error messages.
//!
//! Windows `CredWriteW` enforces a 2560-byte limit per entry on the UTF-16LE
//! encoded password (`password.encode_utf16().count() * 2 <= 2560`), so
//! [`ChunkedStore`] transparently splits secrets exceeding [`CHUNK_LIMIT`] bytes
//! (in either UTF-8 or UTF-16LE) across `{key}#0`, `{key}#1`, ... with a
//! `"{CHUNK_PREFIX}{N}"` header at `{key}`.

use crate::contract::{AppError, AppResult, CredentialStore};
use keyring::Entry;

/// Maximum encoded bytes per chunk in *both* UTF-8 and UTF-16LE (512-byte safety
/// margin below Windows `CRED_MAX_CREDENTIAL_BLOB_SIZE` of 2560 bytes: at most
/// 1024 ASCII/BMP chars or 512 surrogate-pair characters per chunk).
pub const CHUNK_LIMIT: usize = 2048;
const CHUNK_PREFIX: &str = "__mc_chunked__:";

fn chunk_key(key: &str, index: usize) -> String {
    format!("{key}#{index}")
}

fn parse_chunk_count(header: &str) -> Option<usize> {
    header.strip_prefix(CHUNK_PREFIX)?.parse::<usize>().ok()
}

fn utf16_byte_len(s: &str) -> usize {
    s.encode_utf16().count() * 2
}

fn fits_single_entry(s: &str) -> bool {
    s.len() <= CHUNK_LIMIT && utf16_byte_len(s) <= CHUNK_LIMIT
}

/// Splits `s` into slices on valid char boundaries where each slice fits within
/// `max_bytes` in both UTF-8 and UTF-16LE byte length.
fn split_chunks(s: &str, max_bytes: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut utf8_bytes = 0usize;
    let mut utf16_bytes = 0usize;

    for (idx, ch) in s.char_indices() {
        let c_utf8 = ch.len_utf8();
        let c_utf16 = ch.len_utf16() * 2;
        if idx > start && (utf8_bytes + c_utf8 > max_bytes || utf16_bytes + c_utf16 > max_bytes) {
            chunks.push(&s[start..idx]);
            start = idx;
            utf8_bytes = 0;
            utf16_bytes = 0;
        }
        utf8_bytes += c_utf8;
        utf16_bytes += c_utf16;
    }

    if start < s.len() {
        chunks.push(&s[start..]);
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
        crate::privacy::remember_secret(secret);
        let prev_chunks = self.prev_chunk_count(key)?;
        if fits_single_entry(secret) {
            self.inner.set(key, secret)?;
            for i in 0..prev_chunks {
                self.inner.delete(&chunk_key(key, i))?;
            }
            return Ok(());
        }

        let chunks = split_chunks(secret, CHUNK_LIMIT);
        for (i, chunk) in chunks.iter().enumerate() {
            self.inner.set(&chunk_key(key, i), chunk)?;
        }
        self.inner
            .set(key, &format!("{CHUNK_PREFIX}{}", chunks.len()))?;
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
            crate::privacy::remember_secret(&val);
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
        crate::privacy::remember_secret(&out);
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
        assert_eq!(
            store.inner().get("k1").unwrap().as_deref(),
            Some("sk-short")
        );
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

        // Overwrite with shorter chunked secret (2 chunks instead of 4)
        let long_b = "b".repeat(2000);
        store.set("p", &long_b).unwrap();
        assert_eq!(store.get("p").unwrap().as_deref(), Some(long_b.as_str()));
        assert!(store.inner().get("p#1").unwrap().is_some());
        assert_eq!(store.inner().get("p#2").unwrap(), None);
        assert_eq!(store.inner().get("p#3").unwrap(), None);

        // Overwrite with short secret
        store.set("p", "short").unwrap();
        assert_eq!(store.get("p").unwrap().as_deref(), Some("short"));
        assert_eq!(store.inner().get("p#0").unwrap(), None);
        assert_eq!(store.inner().get("p#1").unwrap(), None);
        assert_eq!(store.inner().get("p#2").unwrap(), None);
        assert_eq!(store.inner().get("p#3").unwrap(), None);
    }

    #[test]
    fn chunked_delete_removes_header_and_all_chunks() {
        let store = ChunkedStore::new(InMemoryCredentialStore::new());
        let secret = "x".repeat(3800);
        store.set("p", &secret).unwrap();
        assert!(store.inner().get("p#0").unwrap().is_some());
        assert!(store.inner().get("p#1").unwrap().is_some());
        assert!(store.inner().get("p#2").unwrap().is_some());
        assert!(store.inner().get("p#3").unwrap().is_some());

        store.delete("p").unwrap();
        assert_eq!(store.get("p").unwrap(), None);
        assert_eq!(store.inner().get("p").unwrap(), None);
        assert_eq!(store.inner().get("p#0").unwrap(), None);
        assert_eq!(store.inner().get("p#1").unwrap(), None);
        assert_eq!(store.inner().get("p#2").unwrap(), None);
        assert_eq!(store.inner().get("p#3").unwrap(), None);
    }

    /// Simulates Windows `keyring` `CRED_MAX_CREDENTIAL_BLOB_SIZE` (2560 UTF-16LE bytes).
    struct WindowsUtf16LimitedStore {
        inner: InMemoryCredentialStore,
    }

    impl WindowsUtf16LimitedStore {
        fn new() -> Self {
            Self {
                inner: InMemoryCredentialStore::new(),
            }
        }
    }

    impl CredentialStore for WindowsUtf16LimitedStore {
        fn set(&self, key: &str, secret: &str) -> AppResult<()> {
            if secret.encode_utf16().count() * 2 > 2560 {
                return Err(AppError::internal(
                    "credential store: Attribute 'password encoded as UTF-16' is longer than platform limit of 2560 chars",
                ));
            }
            self.inner.set(key, secret)
        }

        fn get(&self, key: &str) -> AppResult<Option<String>> {
            self.inner.get(key)
        }

        fn delete(&self, key: &str) -> AppResult<()> {
            self.inner.delete(key)
        }
    }

    #[test]
    fn chunked_respects_windows_utf16_2560_byte_limit() {
        let store = ChunkedStore::new(WindowsUtf16LimitedStore::new());
        let cases = [
            "a".repeat(1280),
            "b".repeat(1281),
            // Exact interval (1281..=1800) that previously bypassed UTF-8-only chunking
            format!("eyJ{}", "c".repeat(1597)),
            format!("eyJ{}", "d".repeat(3997)),
            "笑".repeat(1000),
            "🔑".repeat(900),
        ];

        for (idx, secret) in cases.iter().enumerate() {
            let key = format!("win-{idx}");
            store.set(&key, secret).unwrap();
            assert_eq!(store.get(&key).unwrap().as_deref(), Some(secret.as_str()));
        }

        // Overwrite long secret with a short one and verify cleanup
        store.set("win-3", "short").unwrap();
        assert_eq!(store.get("win-3").unwrap().as_deref(), Some("short"));
        assert_eq!(store.inner().get("win-3#0").unwrap(), None);

        store.delete("win-2").unwrap();
        assert_eq!(store.get("win-2").unwrap(), None);
        assert_eq!(store.inner().get("win-2#0").unwrap(), None);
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

        let long_jwt = format!("eyJ{}", "a".repeat(2997));
        store.set(&id, &long_jwt).unwrap();
        assert_eq!(store.get(&id).unwrap().as_deref(), Some(long_jwt.as_str()));

        store.delete(&id).unwrap();
        store.delete(&id).unwrap();
        assert_eq!(store.get(&id).unwrap(), None);
    }

    #[test]
    fn windows_limit_helper_rejects_secret_over_utf16_limit() {
        let store = WindowsUtf16LimitedStore::new();
        let err = store.set("k", &"x".repeat(1281)).unwrap_err();
        assert!(err.message.contains("2560"));
        assert!(store.set("k", &"x".repeat(1280)).is_ok());
        assert_eq!(store.get("k").unwrap().unwrap().len(), 1280);
        store.delete("k").unwrap();
        assert_eq!(store.get("k").unwrap(), None);
    }
}


#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::InMemoryCredentialStore;

    #[test]
    fn chunked_corrupt_headers_missing_chunks_and_keyring_accessors() {
        let store = ChunkedStore::new(InMemoryCredentialStore::new());
        store.inner.set("corrupt", "__mc_chunked__:not-a-number").unwrap();
        assert!(store
            .get("corrupt")
            .unwrap_err()
            .message
            .contains("corrupt chunk header"));
        store.inner.set("missing", "__mc_chunked__:2").unwrap();
        store.inner.set("missing#0", "part").unwrap();
        assert!(store
            .get("missing")
            .unwrap_err()
            .message
            .contains("missing credential chunk"));
        assert_eq!(store.get("absent").unwrap(), None);

        let keyring = KeyringCredentialStore::new("MuseCanvas-cov");
        assert_eq!(keyring.service(), "MuseCanvas-cov");
        let err = map_err(keyring::Error::NoEntry);
        assert!(err.message.contains("credential store:"));

        assert_eq!(split_chunks("", 10), Vec::<&str>::new());
        assert_eq!(split_chunks("abc", 10), vec!["abc"]);
    }

}
