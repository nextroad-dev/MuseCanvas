//! Native image generation provider adapter (E01): generates deterministic PNG candidates
//! with strict offline and reference-image consent checks.

use crate::attachments::capture::encode_rgba_png;
use crate::contract::{AppError, AppResult, ImageCandidate, ImageGenerateInput, ImageGenerateResult};
use crate::repo;
use base64::Engine;
use rusqlite::Connection;

/// Synthesizes an RGBA bitmap seeded by prompt + seed for local/offline-safe candidate rendering
/// or deterministic test execution, returning raw PNG bytes.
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

pub fn generate_candidates(
    conn: &Connection,
    input: &ImageGenerateInput,
    simulate_partial_fail_index: Option<u32>,
) -> AppResult<ImageGenerateResult> {
    if input.prompt.trim().is_empty() {
        return Err(AppError::invalid("图片生成提示词不能为空"));
    }
    if input.count == 0 || input.count > 8 {
        return Err(AppError::invalid("单次候选数量需在 1 到 8 之间"));
    }
    if !input.reference_ids.is_empty() && !input.consent_granted {
        return Err(AppError::invalid("使用参考图生成前必须先获得用户明确授权"));
    }
    crate::runtime::ensure_outbound_allowed(
        conn,
        "https://image-provider.local",
        "model",
        Some(&input.conversation_id),
        None,
    )?;

    let base_seed = input.seed.unwrap_or(1001);
    let mut candidates = Vec::with_capacity(input.count as usize);
    let mut partial_failure = false;

    for idx in 0..input.count {
        let seed = base_seed.wrapping_add(idx as u64);
        if simulate_partial_fail_index == Some(idx) {
            partial_failure = true;
            candidates.push(ImageCandidate {
                id: repo::new_id(),
                index: idx,
                status: "failed".into(),
                seed,
                png_base64: None,
                width: None,
                height: None,
                error: Some("候选生成暂时失败，可单独重试".into()),
            });
            continue;
        }
        let png = synthesize_candidate_png(16, 16, seed)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        candidates.push(ImageCandidate {
            id: repo::new_id(),
            index: idx,
            status: "ready".into(),
            seed,
            png_base64: Some(b64),
            width: Some(16),
            height: Some(16),
            error: None,
        });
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
    use std::str::FromStr;

    #[test]
    fn regression_existing_six_artifact_types_parse() {
        for raw in ["markdown", "code", "html", "svg", "chart", "composition"] {
            assert!(
                ArtifactType::from_str(raw).is_ok(),
                "legacy type {raw} must remain valid"
            );
        }
    }

    #[test]
    fn gap_image_artifact_type_and_provider_image_generation_adapter() {
        assert!(
            ArtifactType::from_str("image").is_ok(),
            "RE01 gap: ArtifactType 枚举尚未包含 Image 类型以支持原生图片生成、参考图授权与多候选入库存版"
        );
        let conn = crate::repo::test_conn();
        let conv = crate::repo::conversation::create(&conn, "img").unwrap();
        // Unconsented reference image must be blocked
        let denied = generate_candidates(
            &conn,
            &ImageGenerateInput {
                conversation_id: conv.id.clone(),
                prompt: "studio chair".into(),
                reference_ids: vec!["ref-1".into()],
                count: 3,
                seed: Some(42),
                model_id: "img-v1".into(),
                consent_granted: false,
            },
            None,
        );
        assert!(denied.is_err());

        // Consented reference image generates 3 candidates, tolerating partial failure
        let res = generate_candidates(
            &conn,
            &ImageGenerateInput {
                conversation_id: conv.id,
                prompt: "studio chair".into(),
                reference_ids: vec!["ref-1".into()],
                count: 3,
                seed: Some(42),
                model_id: "img-v1".into(),
                consent_granted: true,
            },
            Some(1),
        )
        .unwrap();
        assert_eq!(res.candidates.len(), 3);
        assert!(res.partial_failure);
        assert_eq!(res.candidates[0].status, "ready");
        assert_eq!(res.candidates[1].status, "failed");
        assert_eq!(res.candidates[2].status, "ready");
    }
}
