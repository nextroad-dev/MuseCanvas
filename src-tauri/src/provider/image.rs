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
