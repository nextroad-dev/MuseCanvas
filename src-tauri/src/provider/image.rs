//! Native image generation provider adapter (E01): real HTTP provider execution via
//! `reqwest::Client` with strict offline guard, reference-image consent validation,
//! and per-candidate partial failure resilience (zero production simulation flags).

use crate::attachments::capture::encode_rgba_png;
use crate::attachments::sniff::{sniff_attachment, AssetKind};
use crate::contract::{AppError, AppResult, ImageCandidate, ImageGenerateInput, ImageGenerateResult};
use crate::repo;
use base64::Engine;
use rusqlite::Connection;
use serde_json::json;
use std::time::Duration;

/// Synthesizes an RGBA bitmap seeded by prompt + seed (used for deterministic test fixtures).
pub fn synthesize_candidate_png(width: u32, height: u32, seed: u64) -> AppResult<Vec<u8>> {
    let w = width.clamp(1, 2048);
    let h = height.clamp(1, 2048);
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    let r_base = ((seed & 0xff) as u8).wrapping_add(40);
    let g_base = (((seed >> 8) & 0xff) as u8).wrapping_add(70);
    let b_base = (((seed >> 16) & 0xff) as u8).wrapping_add(110);
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) as usize) * 4;
            rgba[idx] = r_base.wrapping_add((x % 64) as u8);
            rgba[idx + 1] = g_base.wrapping_add((y % 64) as u8);
            rgba[idx + 2] = b_base;
            rgba[idx + 3] = 255;
        }
    }
    encode_rgba_png(w, h, &rgba)
}

pub fn validate_image_generation_input(
    conn: &Connection,
    input: &ImageGenerateInput,
    endpoint_url: &str,
) -> AppResult<()> {
    if input.prompt.trim().is_empty() {
        return Err(AppError::invalid("图片生成提示词不能为空"));
    }
    if input.count == 0 || input.count > 8 {
        return Err(AppError::invalid("单次候选数量需在 1 到 8 之间"));
    }
    if !input.reference_ids.is_empty() && !input.consent_granted {
        return Err(AppError::invalid("使用参考图生成前必须先获得用户明确授权"));
    }
    if endpoint_url.trim().is_empty() {
        return Err(AppError::invalid("当前图片模型未配置可用的生成接口地址"));
    }
    crate::runtime::ensure_outbound_allowed(
        conn,
        endpoint_url,
        "model",
        Some(&input.conversation_id),
        None,
    )?;
    Ok(())
}

/// Calls an OpenAI-compatible image generation endpoint (`POST /images/generations` or full URL)
/// for each requested candidate, preserving partial successes when individual calls fail.
pub async fn generate_candidates_http(
    input: &ImageGenerateInput,
    endpoint_url: &str,
    api_key: Option<&str>,
) -> AppResult<ImageGenerateResult> {
    generate_candidates_http_with_refs(input, &input.model_id, endpoint_url, api_key, &[]).await
}

pub async fn generate_candidates_http_with_refs(
    input: &ImageGenerateInput,
    remote_model_id: &str,
    endpoint_url: &str,
    api_key: Option<&str>,
    reference_images_b64: &[String],
) -> AppResult<ImageGenerateResult> {
    generate_candidates_http_with_refs_cancelable(
        input,
        remote_model_id,
        endpoint_url,
        api_key,
        reference_images_b64,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
}

pub async fn generate_candidates_http_with_refs_cancelable(
    input: &ImageGenerateInput,
    remote_model_id: &str,
    endpoint_url: &str,
    api_key: Option<&str>,
    reference_images_b64: &[String],
    cancel: tokio_util::sync::CancellationToken,
) -> AppResult<ImageGenerateResult> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| AppError::internal(format!("初始化图片生成 HTTP 客户端失败：{e}")))?;

    let base_seed = input.seed.unwrap_or(1001);
    let mut candidates = Vec::with_capacity(input.count as usize);
    let mut partial_failure = false;

    for idx in 0..input.count {
        if cancel.is_cancelled() || crate::runtime::is_strict_offline_active() {
            return Err(AppError::new(
                crate::contract::ErrorKind::Network,
                "图片生成已取消或已切换为严格离线模式",
            ));
        }
        let seed = base_seed.wrapping_add(idx as u64);
        let mut payload = json!({
            "model": remote_model_id,
            "prompt": input.prompt,
            "n": 1,
            "seed": seed,
            "response_format": "b64_json",
            "reference_ids": input.reference_ids,
        });
        if !reference_images_b64.is_empty() {
            payload["reference_images"] = json!(reference_images_b64);
        }
        let mut req = client.post(endpoint_url).json(&payload);
        if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key);
        }
        let send_res = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AppError::new(
                    crate::contract::ErrorKind::Network,
                    "图片生成已取消",
                ));
            }
            res = req.send() => res,
        };
        match send_res {
            Ok(resp) if resp.status().is_success() => {
                let body: serde_json::Value = match resp.json().await {
                    Ok(v) => v,
                    Err(e) => {
                        partial_failure = true;
                        candidates.push(ImageCandidate {
                            id: repo::new_id(),
                            index: idx,
                            status: "failed".into(),
                            seed,
                            png_base64: None,
                            width: None,
                            height: None,
                            error: Some(format!("解析图片响应失败：{e}")),
                        });
                        continue;
                    }
                };
                let b64 = body
                    .pointer("/data/0/b64_json")
                    .and_then(|v| v.as_str())
                    .or_else(|| body.get("pngBase64").and_then(|v| v.as_str()));
                let Some(b64_str) = b64 else {
                    partial_failure = true;
                    candidates.push(ImageCandidate {
                        id: repo::new_id(),
                        index: idx,
                        status: "failed".into(),
                        seed,
                        png_base64: None,
                        width: None,
                        height: None,
                        error: Some("服务端未返回 b64_json 图像数据".into()),
                    });
                    continue;
                };
                let decoded = match base64::engine::general_purpose::STANDARD.decode(b64_str) {
                    Ok(bytes) => bytes,
                    Err(_) => {
                        partial_failure = true;
                        candidates.push(ImageCandidate {
                            id: repo::new_id(),
                            index: idx,
                            status: "failed".into(),
                            seed,
                            png_base64: None,
                            width: None,
                            height: None,
                            error: Some("服务端返回的图像 Base64 无效".into()),
                        });
                        continue;
                    }
                };
                match sniff_attachment(&decoded, "candidate.png")
                    .and_then(|s| {
                        if s.kind == AssetKind::Png {
                            crate::export::format::validate_png_bytes(&decoded)
                        } else {
                            Err(AppError::invalid("返回图像非 PNG 格式"))
                        }
                    }) {
                    Ok(info) => {
                        candidates.push(ImageCandidate {
                            id: repo::new_id(),
                            index: idx,
                            status: "ready".into(),
                            seed,
                            png_base64: Some(b64_str.to_owned()),
                            width: Some(info.width),
                            height: Some(info.height),
                            error: None,
                        });
                    }
                    Err(err) => {
                        partial_failure = true;
                        candidates.push(ImageCandidate {
                            id: repo::new_id(),
                            index: idx,
                            status: "failed".into(),
                            seed,
                            png_base64: None,
                            width: None,
                            height: None,
                            error: Some(err.message),
                        });
                    }
                }
            }
            Ok(resp) => {
                partial_failure = true;
                let code = resp.status().as_u16();
                let msg = if code == 401 || code == 403 {
                    format!("图片模型认证失败 (HTTP {code})")
                } else if code == 429 {
                    format!("图片模型触发限流 (HTTP {code})，可稍后重试")
                } else {
                    format!("候选生成失败 (HTTP {code})，可单独重试")
                };
                candidates.push(ImageCandidate {
                    id: repo::new_id(),
                    index: idx,
                    status: "failed".into(),
                    seed,
                    png_base64: None,
                    width: None,
                    height: None,
                    error: Some(msg),
                });
            }
            Err(err) => {
                partial_failure = true;
                candidates.push(ImageCandidate {
                    id: repo::new_id(),
                    index: idx,
                    status: "failed".into(),
                    seed,
                    png_base64: None,
                    width: None,
                    height: None,
                    error: Some(format!("网络传输错误：{err}")),
                });
            }
        }
    }

    Ok(ImageGenerateResult {
        candidates,
        partial_failure,
    })
}

#[cfg(test)]
mod e01 {
    use super::*;
    use crate::contract::ArtifactType;
    use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
    use std::str::FromStr;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[test]
    fn regression_existing_six_artifact_types_parse() {
        for raw in ["markdown", "code", "html", "svg", "chart", "composition"] {
            assert!(
                ArtifactType::from_str(raw).is_ok(),
                "legacy type {raw} must remain valid"
            );
        }
    }

    #[tokio::test]
    async fn real_http_loopback_image_generation_partial_failure_consent_and_strict_offline() {
        assert!(ArtifactType::from_str("image").is_ok());

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_for_route = hits.clone();
        let app = Router::new()
            .route(
                "/images/generations",
                post(
                    |State(counter): State<Arc<AtomicUsize>>, Json(body): Json<serde_json::Value>| async move {
                        let n = counter.fetch_add(1, Ordering::SeqCst);
                        // Fail the 2nd request (index 1) with real HTTP 503 to verify partial failure handling
                        if n == 1 {
                            return (
                                StatusCode::SERVICE_UNAVAILABLE,
                                Json(json!({ "error": "temporary capacity" })),
                            );
                        }
                        let seed = body["seed"].as_u64().unwrap_or(1);
                        let png = synthesize_candidate_png(16, 12, seed).unwrap();
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
                        (StatusCode::OK, Json(json!({ "data": [{ "b64_json": b64 }] })))
                    },
                ),
            )
            .with_state(hits_for_route);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let url = format!("http://{addr}/images/generations");

        let conn = crate::repo::test_conn();
        let conv = crate::repo::conversation::create(&conn, "img").unwrap();

        // 1. Unconsented reference image -> blocked BEFORE HTTP call (0 hits)
        let denied_input = ImageGenerateInput {
            conversation_id: conv.id.clone(),
            prompt: "studio chair".into(),
            reference_ids: vec!["ref-1".into()],
            count: 3,
            seed: Some(42),
            model_id: "img-v1".into(),
            consent_granted: false,
        };
        assert!(validate_image_generation_input(&conn, &denied_input, &url).is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        // 2. Strict offline -> blocked BEFORE HTTP call (0 hits)
        crate::repo::settings::set_strict_offline(&conn, true).unwrap();
        let consented_input = ImageGenerateInput {
            consent_granted: true,
            ..denied_input
        };
        assert!(validate_image_generation_input(&conn, &consented_input, &url).is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);

        // 3. Online + consented -> real HTTP 3 candidates with HTTP 503 partial failure on index 1
        crate::repo::settings::set_strict_offline(&conn, false).unwrap();
        validate_image_generation_input(&conn, &consented_input, &url).unwrap();
        let res = generate_candidates_http(&consented_input, &url, Some("test-key"))
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        assert_eq!(res.candidates.len(), 3);
        assert!(res.partial_failure);
        assert_eq!(res.candidates[0].status, "ready");
        assert_eq!(res.candidates[0].width, Some(16));
        assert_eq!(res.candidates[0].height, Some(12));
        assert_eq!(res.candidates[1].status, "failed");
        assert_eq!(res.candidates[2].status, "ready");

        // 4. Retrying the failed candidate hits HTTP and succeeds
        let retry_input = ImageGenerateInput {
            count: 1,
            seed: Some(43),
            ..consented_input
        };
        let retried = generate_candidates_http(&retry_input, &url, Some("test-key"))
            .await
            .unwrap();
        assert!(!retried.partial_failure);
        assert_eq!(retried.candidates[0].status, "ready");
        assert_eq!(hits.load(Ordering::SeqCst), 4);

        server_handle.abort();
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::{ErrorKind, ImageGenerateInput};
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn input(prompt: &str, count: u32, refs: Vec<String>, consent: bool) -> ImageGenerateInput {
        ImageGenerateInput {
            conversation_id: "conv".into(),
            prompt: prompt.into(),
            reference_ids: refs,
            count,
            seed: Some(7),
            model_id: "img-model".into(),
            consent_granted: consent,
        }
    }

    async fn spawn(app: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), task)
    }

    #[test]
    fn validate_image_generation_input_rejects_each_invalid_field() {
        let conn = crate::repo::test_conn();
        let conv = crate::repo::conversation::create(&conn, "img").unwrap();
        let mut base = input("chair", 1, Vec::new(), true);
        base.conversation_id = conv.id.clone();
        validate_image_generation_input(&conn, &base, "http://127.0.0.1:9/gen").unwrap();

        assert!(validate_image_generation_input(&conn, &ImageGenerateInput { prompt: "   ".into(), ..base.clone() }, "http://x")
            .unwrap_err()
            .message
            .contains("提示词不能为空"));
        assert!(validate_image_generation_input(&conn, &ImageGenerateInput { count: 0, ..base.clone() }, "http://x")
            .unwrap_err()
            .message
            .contains("1 到 8"));
        assert!(validate_image_generation_input(&conn, &ImageGenerateInput { count: 9, ..base.clone() }, "http://x")
            .unwrap_err()
            .message
            .contains("1 到 8"));
        assert!(validate_image_generation_input(&conn, &ImageGenerateInput { reference_ids: vec!["r".into()], consent_granted: false, ..base.clone() }, "http://x")
            .unwrap_err()
            .message
            .contains("授权"));
        assert!(validate_image_generation_input(&conn, &base, "   ")
            .unwrap_err()
            .message
            .contains("接口地址"));
    }

    #[tokio::test]
    async fn image_generation_covers_failure_modes_and_cancel() {
        let png = synthesize_candidate_png(8, 6, 3).unwrap();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let png_b64_for_route = png_b64.clone();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_route = hits.clone();
        let app = Router::new()
            .route(
                "/ok",
                post(move |headers: HeaderMap, Json(body): Json<Value>| {
                    let png_b64 = png_b64_for_route.clone();
                    async move {
                        assert_eq!(headers.get(header::AUTHORIZATION).unwrap(), "Bearer key");
                        assert!(body["reference_images"].is_array());
                        Json(json!({"data": [{"b64_json": png_b64}]}))
                    }
                }),
            )
            .route(
                "/png_base64",
                post(move || {
                    let png_b64 = png_b64.clone();
                    async move { Json(json!({"pngBase64": png_b64})) }
                }),
            )
            .route(
                "/invalid_json",
                post(|| async { (StatusCode::OK, "not json") }),
            )
            .route(
                "/missing_b64",
                post(|| async { Json(json!({"data": []})) }),
            )
            .route(
                "/invalid_b64",
                post(|| async { Json(json!({"data": [{"b64_json": "!!!bad!!!"}]})) }),
            )
            .route(
                "/non_png",
                post(|| async {
                    let bad = base64::engine::general_purpose::STANDARD
                        .encode(b"\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00");
                    Json(json!({"data": [{"b64_json": bad}]}))
                }),
            )
            .route(
                "/bad_image",
                post(|| async {
                    let bad = base64::engine::general_purpose::STANDARD.encode(b"hello world");
                    Json(json!({"data": [{"b64_json": bad}]}))
                }),
            )
            .route(
                "/status_seq",
                post(move || {
                    let n = hits_route.fetch_add(1, Ordering::SeqCst);
                    async move {
                        let code = match n {
                            0 => StatusCode::UNAUTHORIZED,
                            1 => StatusCode::TOO_MANY_REQUESTS,
                            _ => StatusCode::BAD_GATEWAY,
                        };
                        (code, "err")
                    }
                }),
            )
            .route(
                "/slow",
                post(|| async {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    Json(json!({"data": []}))
                }),
            );
        let (base, server) = spawn(app).await;

        // Success with reference images, pngBase64 fallback, and empty api key.
        let mut req = input("chair", 1, vec!["ref-1".into()], true);
        req.seed = None;
        let result = generate_candidates_http_with_refs(
            &req,
            "remote-model",
            &format!("{base}/ok"),
            Some("key"),
            &["ref-b64".into()],
        )
        .await
        .unwrap();
        assert!(!result.partial_failure);
        assert_eq!(result.candidates[0].status, "ready");
        assert_eq!(result.candidates[0].seed, 1001);

        let fallback = generate_candidates_http_with_refs_cancelable(
            &input("chair", 1, Vec::new(), true),
            "remote",
            &format!("{base}/png_base64"),
            Some("   "),
            &[],
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(fallback.candidates[0].status, "ready");

        // Each malformed success response becomes a failed candidate.
        for (path, expected) in [
            ("/invalid_json", "解析图片响应失败"),
            ("/missing_b64", "未返回 b64_json"),
            ("/invalid_b64", "Base64 无效"),
            ("/non_png", "非 PNG 格式"),
            ("/bad_image", "纯文本"),
        ] {
            let res = generate_candidates_http(
                &input("chair", 1, Vec::new(), true),
                &format!("{base}{path}"),
                None,
            )
            .await
            .unwrap();
            assert!(res.partial_failure, "{path}");
            assert_eq!(res.candidates[0].status, "failed", "{path}");
            assert!(res.candidates[0].error.as_deref().unwrap().contains(expected), "{path}: {:?}", res.candidates[0].error);
        }

        // HTTP 401 / 429 / other mapping.
        let statuses = generate_candidates_http(
            &input("chair", 3, Vec::new(), true),
            &format!("{base}/status_seq"),
            None,
        )
        .await
        .unwrap();
        assert!(statuses.partial_failure);
        assert!(statuses.candidates[0].error.as_deref().unwrap().contains("认证失败"));
        assert!(statuses.candidates[1].error.as_deref().unwrap().contains("限流"));
        assert!(statuses.candidates[2].error.as_deref().unwrap().contains("候选生成失败"));

        // Network transport error.
        let net_err = generate_candidates_http(
            &input("chair", 1, Vec::new(), true),
            "http://127.0.0.1:9/gen",
            None,
        )
        .await
        .unwrap();
        assert!(net_err.partial_failure);
        assert!(net_err.candidates[0].error.as_deref().unwrap().contains("网络传输错误"));

        // Pre-cancelled token rejects before any request.
        let cancelled = tokio_util::sync::CancellationToken::new();
        cancelled.cancel();
        let err = generate_candidates_http_with_refs_cancelable(
            &input("chair", 1, Vec::new(), true),
            "remote",
            &format!("{base}/slow"),
            None,
            &[],
            cancelled,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);

        // In-flight cancellation during send.
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancel2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            cancel2.cancel();
        });
        let err = generate_candidates_http_with_refs_cancelable(
            &input("chair", 1, Vec::new(), true),
            "remote",
            &format!("{base}/slow"),
            None,
            &[],
            cancel,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        assert!(err.message.contains("取消"));

        server.abort();
    }
}
