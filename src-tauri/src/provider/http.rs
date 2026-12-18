//! HTTP helpers shared by adapters: URL building, sending with cancellation and
//! classifying failures into [`AppError`] kinds.

use crate::contract::{AppError, AppResult, ErrorKind};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// Longest provider error detail (in chars) copied into an [`AppError`] message.
const MAX_DETAIL_CHARS: usize = 300;

/// Joins a base URL (with or without trailing `/`) and a relative path.
pub fn endpoint(base_url: &str, path: &str) -> String {
    format!("{}/{}", base_url.trim_end_matches('/'), path.trim_start_matches('/'))
}

/// Transport-level failures (connect, timeout, broken body) map to `Network`.
pub fn network_error(e: &reqwest::Error) -> AppError {
    if e.is_builder() {
        return AppError::invalid(format!("invalid request: {e}"));
    }
    let what = if e.is_timeout() {
        "request timed out"
    } else if e.is_connect() {
        "connection failed"
    } else {
        "network error"
    };
    AppError::new(ErrorKind::Network, format!("{what}: {}", error_chain(e)))
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut msg = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        src = s.source();
    }
    msg
}

/// Sends a request and checks its status. Returns `Ok(None)` if `cancel` fires first.
pub async fn send(
    req: reqwest::RequestBuilder,
    cancel: Option<&CancellationToken>,
) -> AppResult<Option<reqwest::Response>> {
    let resp = match cancel {
        Some(token) => tokio::select! {
            biased;
            _ = token.cancelled() => return Ok(None),
            r = req.send() => r,
        },
        None => req.send().await,
    }
    .map_err(|e| network_error(&e))?;
    check_status(resp).await.map(Some)
}

/// Sends a GET-style request and decodes the JSON body.
pub async fn get_json(req: reqwest::RequestBuilder) -> AppResult<Value> {
    let resp = send(req, None).await?.ok_or_else(|| AppError::internal("request cancelled"))?;
    let text = resp.text().await.map_err(|e| network_error(&e))?;
    serde_json::from_str(&text).map_err(|e| {
        AppError::new(ErrorKind::Provider, format!("invalid JSON response: {e}: {}", truncate(&text)))
    })
}

async fn check_status(resp: reqwest::Response) -> AppResult<reqwest::Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().await.unwrap_or_default();
    Err(status_error(status.as_u16(), &body))
}

/// Maps a non-2xx response to an error: 401/403 -> Auth, 429 -> RateLimit, else Provider.
pub fn status_error(status: u16, body: &str) -> AppError {
    let kind = match status {
        401 | 403 => ErrorKind::Auth,
        429 => ErrorKind::RateLimit,
        _ => ErrorKind::Provider,
    };
    let detail = body_detail(body);
    let message = if detail.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {detail}")
    };
    AppError::new(kind, message)
}

/// Extracts a human-readable message from an error body (JSON or plain text).
fn body_detail(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => {
            let msg = v.get("error").map(error_message).filter(|m| !m.is_empty()).or_else(|| {
                ["message", "detail"].iter().find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_owned))
            });
            truncate(msg.as_deref().unwrap_or(body.trim()))
        }
        Err(_) => truncate(body.trim()),
    }
}

/// Message of an `error` value: `{"message": ..}` (OpenAI / Anthropic) or a plain string.
pub fn error_message(err: &Value) -> String {
    match err {
        Value::String(s) => s.clone(),
        Value::Object(o) => match o.get("message").and_then(Value::as_str) {
            Some(m) => match o.get("type").and_then(Value::as_str) {
                Some(t) if !t.is_empty() => format!("{m} ({t})"),
                _ => m.to_owned(),
            },
            None => err.to_string(),
        },
        other => other.to_string(),
    }
}

pub fn truncate(s: &str) -> String {
    if s.chars().count() <= MAX_DETAIL_CHARS {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(MAX_DETAIL_CHARS).collect();
    out.push('…');
    out
}

/// Error for a malformed event payload.
pub fn bad_chunk(e: &serde_json::Error, data: &str) -> AppError {
    AppError::new(ErrorKind::Provider, format!("malformed stream event: {e}: {}", truncate(data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_trims_slashes() {
        assert_eq!(endpoint("https://x/v1/", "/models"), "https://x/v1/models");
        assert_eq!(endpoint("https://x/v1", "models"), "https://x/v1/models");
    }

    #[test]
    fn status_mapping() {
        assert_eq!(status_error(401, "").kind, ErrorKind::Auth);
        assert_eq!(status_error(403, "").kind, ErrorKind::Auth);
        assert_eq!(status_error(429, "").kind, ErrorKind::RateLimit);
        assert_eq!(status_error(500, "").kind, ErrorKind::Provider);
        assert_eq!(status_error(500, "").message, "HTTP 500");
        let e = status_error(400, r#"{"error":{"message":"bad model","type":"invalid_request_error"}}"#);
        assert_eq!(e.message, "HTTP 400: bad model (invalid_request_error)");
        assert_eq!(status_error(502, "  <html>gateway</html> ").message, "HTTP 502: <html>gateway</html>");
        assert_eq!(status_error(404, r#"{"message":"nope"}"#).message, "HTTP 404: nope");
    }

    #[test]
    fn truncates_long_details() {
        let long = "é".repeat(1000);
        let t = truncate(&long);
        assert_eq!(t.chars().count(), MAX_DETAIL_CHARS + 1);
        assert!(t.ends_with('…'));
    }
}
