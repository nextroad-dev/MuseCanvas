//! Registry of in-flight local search cancellation tokens.

use std::collections::HashMap;
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Tracks active search requests so the UI can cancel long queries or rebuilds.
#[derive(Default)]
pub struct SearchCancelRegistry {
    tokens: Mutex<HashMap<String, CancellationToken>>,
}

impl SearchCancelRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new cancellation token under `search_id` and returns it.
    pub fn register(&self, search_id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        if let Ok(mut map) = self.tokens.lock() {
            if let Some(prev) = map.insert(search_id.to_owned(), token.clone()) {
                prev.cancel();
            }
        }
        token
    }

    /// Cancels an active search if present. Returns `true` if a token was found.
    pub fn cancel(&self, search_id: &str) -> bool {
        if let Ok(map) = self.tokens.lock() {
            if let Some(token) = map.get(search_id) {
                token.cancel();
                return true;
            }
        }
        false
    }

    /// Removes the token entry once a search has completed.
    pub fn finish(&self, search_id: &str) {
        if let Ok(mut map) = self.tokens.lock() {
            map.remove(search_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_cancel_and_finish() {
        let reg = SearchCancelRegistry::new();
        let tok = reg.register("s1");
        assert!(!tok.is_cancelled());
        assert!(reg.cancel("s1"));
        assert!(tok.is_cancelled());
        assert!(!reg.cancel("missing"));
        reg.finish("s1");
        assert!(!reg.cancel("s1"));
    }

    #[test]
    fn replacing_same_id_cancels_previous_token() {
        let reg = SearchCancelRegistry::new();
        let first = reg.register("s1");
        let second = reg.register("s1");
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
    }

    #[test]
    fn poisoned_registry_lock_is_tolerated() {
        let reg = SearchCancelRegistry::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = reg.tokens.lock().unwrap();
            panic!("poison registry lock");
        }));
        let token = reg.register("s2");
        assert!(!token.is_cancelled());
        assert!(!reg.cancel("s2"));
        reg.finish("s2");
    }
}
