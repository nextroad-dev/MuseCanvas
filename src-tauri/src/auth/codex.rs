//! ChatGPT / Codex OAuth 2.0 PKCE engine (Phase 0 stub).

use crate::contract::{AppError, CodexAuthState, Provider};
use tokio_util::sync::CancellationToken;

/// Credential store key for a Codex provider's OAuth access token.
pub fn codex_access_key(provider_id: &str) -> String {
    format!("codex:{provider_id}:access")
}

/// Credential store key for a Codex provider's OAuth refresh token.
pub fn codex_refresh_key(provider_id: &str) -> String {
    format!("codex:{provider_id}:refresh")
}

/// State for an in-flight Codex OAuth login attempt.
#[derive(Debug, Clone)]
pub struct PendingLogin {
    pub login_id: String,
    pub provider_id: Option<String>,
    pub state_param: String,
    pub code_verifier: String,
    pub redirect_uri: String,
    pub status: CodexAuthState,
    pub provider: Option<Provider>,
    pub error: Option<AppError>,
    pub cancel: CancellationToken,
}
