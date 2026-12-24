//! HTTP helpers shared by adapters: URL building, sending with cancellation and
//! classifying failures into [`AppError`] kinds.

use crate::contract::{AppError, AppResult, AuthMode, ErrorKind, RemoteModel};
use serde_json::Value;
use std::collections::HashSet;
use tokio_util::sync::CancellationToken;

/// Longest provider error detail (in chars) copied into an [`AppError`] message.
const MAX_DETAIL_CHARS: usize = 300;

/// Joins a base URL (with or without trailing `/`) and a relative path.
pub fn endpoint(base_url: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// Transport-level failures (connect, timeout, broken body) map to `Network`.
pub fn network_error(e: &reqwest::Error) -> AppError {
    if e.is_builder() {
        return AppError::invalid("invalid request: could not build provider request");
    }
    let what = if e.is_timeout() {
        "request timed out"
    } else if e.is_connect() {
        "connection failed"
    } else {
        "network error"
    };
    let detail = error_chain(e);
    let detail = match e.url() {
        Some(url) => detail.replace(url.as_str(), "[endpoint]"),
        None => detail,
    };
    AppError::new(ErrorKind::Network, format!("{what}: {detail}"))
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
    let request = tokio::time::timeout(super::STREAM_IDLE_TIMEOUT, async {
        let response = req.send().await.map_err(|e| network_error(&e))?;
        check_status(response).await
    });
    let resp = match cancel {
        Some(token) => tokio::select! {
            biased;
            _ = token.cancelled() => return Ok(None),
            r = request => r,
        },
        None => request.await,
    }
    .map_err(|_| AppError::new(ErrorKind::Network, "provider request timed out waiting for a response"))??;
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Ok(None);
    }
    Ok(Some(resp))
}

/// Sends a GET-style request and decodes the JSON body.
pub async fn get_json(req: reqwest::RequestBuilder) -> AppResult<Value> {
    let resp = send(req, None)
        .await?
        .ok_or_else(|| AppError::internal("request cancelled"))?;
    let text = resp.text().await.map_err(|e| network_error(&e))?;
    serde_json::from_str(&text).map_err(|e| {
        AppError::new(
            ErrorKind::Provider,
            format!("invalid JSON response: {e}: {}", truncate(&text)),
        )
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
            let msg = v
                .get("error")
                .map(error_message)
                .filter(|m| !m.is_empty())
                .or_else(|| {
                    ["message", "detail"]
                        .iter()
                        .find_map(|k| v.get(*k).and_then(Value::as_str).map(str::to_owned))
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
    let redacted = crate::privacy::redact_diagnostic(s);
    let s = redacted.as_str();
    if s.chars().count() <= MAX_DETAIL_CHARS {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(MAX_DETAIL_CHARS).collect();
    out.push('…');
    out
}

/// Known OpenAI / Responses reasoning effort values accepted from remote metadata.
const KNOWN_REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh"];

/// Parses model lists from OpenAI (`{ data }`), Codex/Ollama (`{ models }`), or bare JSON arrays.
/// Uses API-key visibility rules (filters `supported_in_api == false`).
pub fn parse_remote_models(v: &Value) -> AppResult<Vec<RemoteModel>> {
    parse_remote_models_for_auth(v, AuthMode::ApiKey)
}

/// Parses model lists respecting authentication channel visibility rules.
/// For `AuthMode::CodexOAuth`, subscription-visible models are retained even when
/// `supported_in_api == false`, because that flag describes the API-key endpoint.
pub fn parse_remote_models_for_auth(v: &Value, auth_mode: AuthMode) -> AppResult<Vec<RemoteModel>> {
    let items = v
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| v.get("data").and_then(Value::as_array))
        .or_else(|| v.as_array())
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::Provider,
                "models response has no `data` or `models` array",
            )
        })?;

    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if matches!(
            item.get("visibility").and_then(Value::as_str),
            Some("hide" | "hidden")
        ) {
            continue;
        }
        if auth_mode != AuthMode::CodexOAuth
            && item.get("supported_in_api").and_then(Value::as_bool) == Some(false)
        {
            continue;
        }
        let remote_id = ["slug", "id", "model", "name"].iter().find_map(|k| {
            item.get(*k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
        let Some(remote_id) = remote_id else {
            continue;
        };
        if !seen.insert(remote_id.to_owned()) {
            continue;
        }
        let name = ["display_name", "name"]
            .iter()
            .find_map(|k| {
                item.get(*k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(remote_id);

        let context_tokens = positive_u32(item, &["context_window", "context_length", "max_context_tokens"]);
        let mut max_input_tokens = positive_u32(item, &["max_input_tokens", "inputTokenLimit", "input_token_limit"]);
        let mut max_output_tokens = positive_u32(item, &["max_output_tokens", "outputTokenLimit", "max_completion_tokens", "output_token_limit"]);

        // Reject contradictory capacities rather than displaying impossible bounds.
        if let Some(ctx) = context_tokens {
            if max_input_tokens.is_some_and(|inp| inp > ctx) {
                max_input_tokens = None;
            }
            if max_output_tokens.is_some_and(|out_lim| out_lim > ctx) {
                max_output_tokens = None;
            }
        }

        let reasoning_levels = parse_reasoning_levels(item);
        let is_chat_model = if super::capabilities::is_non_chat_model(remote_id) {
            Some(false)
        } else {
            None
        };
        out.push(RemoteModel {
            remote_id: remote_id.to_owned(),
            name: name.to_owned(),
            context_tokens,
            max_input_tokens,
            max_output_tokens,
            reasoning_levels,
            is_chat_model,
        });
    }
    Ok(out)
}

fn positive_u32(item: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter()
        .find_map(|k| {
            let v = item.get(*k)?;
            let n = v.as_u64()?;
            if n == 0 {
                return None;
            }
            u32::try_from(n).ok()
        })
}

fn parse_reasoning_levels(item: &Value) -> Vec<String> {
    let raw = item
        .get("supported_reasoning_levels")
        .or_else(|| item.get("reasoning_levels"))
        .and_then(Value::as_array);
    let Some(levels) = raw else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in levels {
        let Some(effort) = entry
            .as_str()
            .or_else(|| entry.get("effort").and_then(Value::as_str))
            .map(|s| s.trim().to_ascii_lowercase())
        else {
            continue;
        };
        if KNOWN_REASONING_EFFORTS.contains(&effort.as_str()) && seen.insert(effort.clone()) {
            out.push(effort);
        }
    }
    out
}

/// Error for a malformed event payload.
pub fn bad_chunk(e: &serde_json::Error, data: &str) -> AppError {
    AppError::new(
        ErrorKind::Provider,
        format!("malformed stream event: {e}: {}", truncate(data)),
    )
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
        let e = status_error(
            400,
            r#"{"error":{"message":"bad model","type":"invalid_request_error"}}"#,
        );
        assert_eq!(e.message, "HTTP 400: bad model (invalid_request_error)");
        assert_eq!(
            status_error(502, "  <html>gateway</html> ").message,
            "HTTP 502: <html>gateway</html>"
        );
        assert_eq!(
            status_error(404, r#"{"message":"nope"}"#).message,
            "HTTP 404: nope"
        );
    }

    #[test]
    fn truncates_long_details() {
        let long = "é".repeat(1000);
        let t = truncate(&long);
        assert_eq!(t.chars().count(), MAX_DETAIL_CHARS + 1);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn parses_codex_metadata_without_dropping_subscription_models_and_rejects_bad_values() {
        let payload = serde_json::json!({
            "models": [
                {
                    "slug": "gpt-5.4",
                    "display_name": "GPT-5.4",
                    "visibility": "list",
                    "supported_in_api": false,
                    "context_window": 400000,
                    "max_input_tokens": 272000,
                    "max_output_tokens": 128000,
                    "supported_reasoning_levels": [
                        { "effort": "low" },
                        "medium",
                        { "effort": "HIGH" },
                        "low",
                        { "effort": "xhigh" },
                        "bogus-tier"
                    ]
                },
                {
                    "slug": "gpt-5.1-codex-mini",
                    "display_name": "Codex Mini",
                    "visibility": "list",
                    "context_window": 200000,
                    "max_input_tokens": 999999,
                    "max_output_tokens": -10,
                    "supported_reasoning_levels": ["low", "high"]
                },
                {
                    "slug": "hidden-model",
                    "visibility": "hide"
                }
            ]
        });

        let codex_models = parse_remote_models_for_auth(&payload, AuthMode::CodexOAuth).unwrap();
        assert_eq!(codex_models.len(), 2);
        let first = &codex_models[0];
        assert_eq!(first.remote_id, "gpt-5.4");
        assert_eq!(first.context_tokens, Some(400_000));
        assert_eq!(first.max_input_tokens, Some(272_000));
        assert_eq!(first.max_output_tokens, Some(128_000));
        assert_eq!(first.reasoning_levels, vec!["low", "medium", "high", "xhigh"]);

        let second = &codex_models[1];
        assert_eq!(second.context_tokens, Some(200_000));
        // Contradictory input (> context) and negative output are rejected.
        assert_eq!(second.max_input_tokens, None);
        assert_eq!(second.max_output_tokens, None);
        assert_eq!(second.reasoning_levels, vec!["low", "high"]);

        // API-key mode still filters supported_in_api == false.
        let api_models = parse_remote_models_for_auth(&payload, AuthMode::ApiKey).unwrap();
        assert_eq!(api_models.len(), 1);
        assert_eq!(api_models[0].remote_id, "gpt-5.1-codex-mini");
    }

    fn spawn_raw_server(response: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/")
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[test]
    fn error_message_handles_string_missing_message_and_non_object() {
        assert_eq!(error_message(&serde_json::json!("plain error")), "plain error");
        assert_eq!(
            error_message(&serde_json::json!({"code": 42})),
            "{\"code\":42}"
        );
        assert_eq!(error_message(&serde_json::json!(42)), "42");
    }

    #[test]
    fn parse_remote_models_errors_and_edge_cases() {
        let err = parse_remote_models(&serde_json::json!({"object": "list"})).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("no `data` or `models` array"));

        let payload = serde_json::json!({
            "models": [
                {"display_name": "no identifier"},
                {"id": "dup", "display_name": "First"},
                {"id": "dup", "display_name": "Second"},
                {"id": "embedding-1", "context_window": 0, "max_output_tokens": 10},
                {"id": "ctx-model", "context_window": 1000, "max_input_tokens": 1000, "max_output_tokens": 2000},
                {"id": "ctx-model-2", "context_window": 1000, "max_input_tokens": 5000, "max_output_tokens": 500},
                {"id": "bad-levels", "supported_reasoning_levels": [123, null, {"effort": 7}, {"effort": "high"}, "high"]}
            ]
        });
        let models = parse_remote_models(&payload).unwrap();
        let ids: Vec<_> = models.iter().map(|m| m.remote_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["dup", "embedding-1", "ctx-model", "ctx-model-2", "bad-levels"]
        );
        assert_eq!(models[1].context_tokens, None);
        assert_eq!(models[1].max_output_tokens, Some(10));
        assert_eq!(models[1].is_chat_model, Some(false));
        assert_eq!(models[2].max_input_tokens, Some(1000));
        assert_eq!(models[2].max_output_tokens, None);
        assert_eq!(models[3].max_input_tokens, None);
        assert_eq!(models[3].max_output_tokens, Some(500));
        assert_eq!(models[4].reasoning_levels, vec!["high"]);
    }

    #[test]
    fn bad_chunk_reports_malformed_event_with_truncation() {
        let err = serde_json::from_str::<Value>("{bad").unwrap_err();
        let long = "x".repeat(400);
        let mapped = bad_chunk(&err, &long);
        assert_eq!(mapped.kind, ErrorKind::Provider);
        assert!(mapped.message.starts_with("malformed stream event:"));
        assert!(mapped.message.ends_with('…'));
    }

    #[tokio::test]
    async fn network_error_classifies_builder_connect_timeout_and_other_failures() {
        // Builder error from an invalid URL.
        let err = client()
            .get("http://[::1")
            .send()
            .await
            .unwrap_err();
        assert!(err.is_builder());
        let mapped = network_error(&err);
        assert_eq!(mapped.kind, ErrorKind::Invalid);
        assert!(mapped.message.starts_with("invalid request:"));

        // Connection refused (connect classification).
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let err = client()
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap_err();
        let mapped = network_error(&err);
        assert_eq!(mapped.kind, ErrorKind::Network);
        if err.is_connect() {
            assert!(mapped.message.starts_with("connection failed:"));
        }

        // Timeout classification against a silent local listener.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
        });
        let quick = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_millis(40))
            .build()
            .unwrap();
        let err = quick
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap_err();
        assert!(err.is_timeout());
        let mapped = network_error(&err);
        assert_eq!(mapped.kind, ErrorKind::Network);
        assert!(mapped.message.starts_with("request timed out:"));

        // Other transport failure (truncated body).
        let url = spawn_raw_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\nConnection: close\r\n\r\nabc".to_vec(),
        );
        let resp = client().get(url).send().await.unwrap();
        let err = resp.text().await.unwrap_err();
        assert!(!err.is_builder());
        assert!(!err.is_timeout());
        assert!(!err.is_connect());
        let mapped = network_error(&err);
        assert_eq!(mapped.kind, ErrorKind::Network);
        assert!(mapped.message.starts_with("network error:"));
    }

    #[tokio::test]
    async fn get_json_reports_invalid_json_body() {
        let url = spawn_raw_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot json!"
                .to_vec(),
        );
        let err = get_json(client().get(url)).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.starts_with("invalid JSON response:"));
    }
}
