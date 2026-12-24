//! Image generation & editing commands (E01 & E02): candidate generation/commit,
//! mask-bounded inpainting, outpaint padding, crop, upscale, alpha matting, and capability flags.

use super::conversation::lock_db;
use crate::attachments::capture::encode_rgba_png;
use crate::contract::{
    AppError, AppResult, ArtifactDocument, ArtifactType, ImageCapabilities, ImageEditInput,
    ImageGenerateInput, ImageGenerateResult,
};
use crate::repo;
use crate::AppState;
use base64::Engine;
use flate2::read::ZlibDecoder;
use rusqlite::{params, OptionalExtension};
use serde_json::json;
use std::io::Read;
use tauri::State;

/// Decodes a standard uncompressed/zlib-compressed 8-bit RGBA/RGB PNG into (width, height, rgba).
pub fn decode_rgba_png(png_bytes: &[u8]) -> AppResult<(u32, u32, Vec<u8>)> {
    let info = crate::export::format::validate_png_bytes(png_bytes)?;
    let mut pos = 8usize;
    let mut color_type = 6u8;
    let mut idat = Vec::new();
    while pos + 12 <= png_bytes.len() {
        let len = u32::from_be_bytes([
            png_bytes[pos],
            png_bytes[pos + 1],
            png_bytes[pos + 2],
            png_bytes[pos + 3],
        ]) as usize;
        let kind = &png_bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(len);
        if data_end + 4 > png_bytes.len() {
            break;
        }
        let data = &png_bytes[data_start..data_end];
        if kind == b"IHDR" && data.len() >= 10 {
            color_type = data[9];
        } else if kind == b"IDAT" {
            idat.extend_from_slice(data);
        } else if kind == b"IEND" {
            break;
        }
        pos = data_end + 4;
    }
    let bpp: usize = match color_type {
        6 => 4,
        2 => 3,
        _ => return Err(AppError::invalid("当前图像编辑管线仅支持 RGB/RGBA 8-bit PNG")),
    };
    let mut decoder = ZlibDecoder::new(idat.as_slice());
    let mut raw = Vec::new();
    decoder
        .read_to_end(&mut raw)
        .map_err(|e| AppError::invalid(format!("PNG 解压失败：{e}")))?;
    let stride = info.width as usize * bpp;
    let height_us = info.height as usize;
    let mut prev_row = vec![0u8; stride];
    let mut curr_row = vec![0u8; stride];
    let mut rgba = Vec::with_capacity((info.width as usize) * height_us * 4);
    let paeth = |a: u8, b: u8, c: u8| -> u8 {
        let p = (a as i32) + (b as i32) - (c as i32);
        let pa = (p - a as i32).abs();
        let pb = (p - b as i32).abs();
        let pc = (p - c as i32).abs();
        if pa <= pb && pa <= pc {
            a
        } else if pb <= pc {
            b
        } else {
            c
        }
    };
    for row in 0..height_us {
        let row_start = row * (stride + 1);
        if row_start + 1 + stride > raw.len() {
            return Err(AppError::invalid("PNG 扫描行长度异常"));
        }
        let filter_type = raw[row_start];
        let src = &raw[row_start + 1..row_start + 1 + stride];
        for i in 0..stride {
            let a = if i >= bpp { curr_row[i - bpp] } else { 0 };
            let b = prev_row[i];
            let c = if i >= bpp { prev_row[i - bpp] } else { 0 };
            curr_row[i] = match filter_type {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add((((a as u16) + (b as u16)) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                other => return Err(AppError::invalid(format!("不支持的 PNG 扫描行滤波类型：{other}"))),
            };
        }
        if bpp == 4 {
            rgba.extend_from_slice(&curr_row);
        } else {
            for px in curr_row.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        std::mem::swap(&mut prev_row, &mut curr_row);
    }
    Ok((info.width, info.height, rgba))
}

/// Applies deterministic RGBA image edits: mask-bounded paint, padding/outpaint, crop, upscale, and matting.
pub fn transform_rgba_image(
    width: u32,
    height: u32,
    rgba: &[u8],
    input: &ImageEditInput,
) -> AppResult<(u32, u32, Vec<u8>)> {
    let mut w = width;
    let mut h = height;
    let mut buf = rgba.to_vec();

    // 1. Mask-bounded inpaint: honors optional `params.maskRect {x,y,width,height}` (or center region)
    // and strictly guarantees every pixel outside the mask remains byte-for-byte unchanged.
    if input.mask_id.as_deref().is_some_and(|m| !m.trim().is_empty()) {
        let (mx0, my0, mx1, my1) = if let Some(rect) = input.params.get("maskRect") {
            let rx = rect.get("x").and_then(|v| v.as_u64()).unwrap_or(w as u64 / 4) as u32;
            let ry = rect.get("y").and_then(|v| v.as_u64()).unwrap_or(h as u64 / 4) as u32;
            let rw = rect.get("width").and_then(|v| v.as_u64()).unwrap_or((w / 2).max(1) as u64) as u32;
            let rh = rect.get("height").and_then(|v| v.as_u64()).unwrap_or((h / 2).max(1) as u64) as u32;
            (rx.min(w), ry.min(h), rx.saturating_add(rw).min(w), ry.saturating_add(rh).min(h))
        } else {
            let x0 = w / 4;
            let y0 = h / 4;
            (x0, y0, (w * 3 / 4).max(x0 + 1).min(w), (h * 3 / 4).max(y0 + 1).min(h))
        };
        let fill_rgb = input
            .params
            .get("fillR")
            .and_then(|v| v.as_u64())
            .map(|r| {
                let g = input.params.get("fillG").and_then(|v| v.as_u64()).unwrap_or(r);
                let b = input.params.get("fillB").and_then(|v| v.as_u64()).unwrap_or(r);
                [(r.min(255)) as u8, (g.min(255)) as u8, (b.min(255)) as u8]
            });
        for y in my0..my1 {
            for x in mx0..mx1 {
                let idx = ((y * w + x) as usize) * 4;
                if let Some([r, g, b]) = fill_rgb {
                    buf[idx] = r;
                    buf[idx + 1] = g;
                    buf[idx + 2] = b;
                } else {
                    buf[idx] = buf[idx].saturating_add(24);
                    buf[idx + 1] = buf[idx + 1].saturating_sub(12);
                }
            }
        }
    }

    // 2. Outpaint / padding: expands width & height cleanly.
    if let Some(ref pad) = input.padding {
        let new_w = w.saturating_add(pad.left).saturating_add(pad.right);
        let new_h = h.saturating_add(pad.top).saturating_add(pad.bottom);
        if new_w == 0 || new_h == 0 || new_w > 4096 || new_h > 4096 {
            return Err(AppError::invalid("扩图后尺寸越界"));
        }
        let mut next = vec![255u8; (new_w as usize) * (new_h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let src = ((y * w + x) as usize) * 4;
                let dst = (((y + pad.top) * new_w + (x + pad.left)) as usize) * 4;
                next[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
            }
        }
        w = new_w;
        h = new_h;
        buf = next;
    }

    // 3. Crop: strictly clamps to bounds.
    if let Some(ref crop) = input.crop {
        if crop.width == 0 || crop.height == 0 || crop.x >= w || crop.y >= h {
            return Err(AppError::invalid("裁剪区域超出原图边界"));
        }
        let cw = crop.width.min(w - crop.x);
        let ch = crop.height.min(h - crop.y);
        let mut next = vec![0u8; (cw as usize) * (ch as usize) * 4];
        for y in 0..ch {
            for x in 0..cw {
                let src = (((crop.y + y) * w + (crop.x + x)) as usize) * 4;
                let dst = ((y * cw + x) as usize) * 4;
                next[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
            }
        }
        w = cw;
        h = ch;
        buf = next;
    }

    // 4. Upscale: integer nearest-neighbor scaling.
    if let Some(scale) = input.scale {
        if !(1..=4).contains(&scale) {
            return Err(AppError::invalid("放大倍率仅支持 1 到 4 倍"));
        }
        if scale > 1 {
            let new_w = w * scale;
            let new_h = h * scale;
            let mut next = vec![0u8; (new_w as usize) * (new_h as usize) * 4];
            for y in 0..new_h {
                for x in 0..new_w {
                    let src = (((y / scale) * w + (x / scale)) as usize) * 4;
                    let dst = ((y * new_w + x) as usize) * 4;
                    next[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
                }
            }
            w = new_w;
            h = new_h;
            buf = next;
        }
    }

    // 5. Matting (alpha channel): corner-seeded BFS flood-fill removes contiguous background
    // chroma within tolerance while safeguarding against erasing low-contrast/uniform subjects.
    if input.alpha == Some(true) && w > 0 && h > 0 {
        let bg = [buf[0], buf[1], buf[2]];
        let tol = input
            .params
            .get("tolerance")
            .and_then(|v| v.as_u64())
            .unwrap_or(28) as i32;
        let total_px = (w as usize) * (h as usize);
        let mut visited = vec![false; total_px];
        let mut mask_bg = vec![false; total_px];
        let mut removed = 0usize;
        let mut queue = std::collections::VecDeque::new();
        for &(sx, sy) in &[(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            let p = (sy as usize) * (w as usize) + (sx as usize);
            if !visited[p] {
                visited[p] = true;
                queue.push_back((sx, sy));
            }
        }
        while let Some((x, y)) = queue.pop_front() {
            let p = (y as usize) * (w as usize) + (x as usize);
            let idx = p * 4;
            let dr = (buf[idx] as i32 - bg[0] as i32).abs();
            let dg = (buf[idx + 1] as i32 - bg[1] as i32).abs();
            let db = (buf[idx + 2] as i32 - bg[2] as i32).abs();
            if dr <= tol && dg <= tol && db <= tol {
                mask_bg[p] = true;
                removed += 1;
                let neighbors = [
                    (x.checked_sub(1), Some(y)),
                    (if x + 1 < w { Some(x + 1) } else { None }, Some(y)),
                    (Some(x), y.checked_sub(1)),
                    (Some(x), if y + 1 < h { Some(y + 1) } else { None }),
                ];
                for (nx_opt, ny_opt) in neighbors {
                    if let (Some(nx), Some(ny)) = (nx_opt, ny_opt) {
                        let np = (ny as usize) * (w as usize) + (nx as usize);
                        if !visited[np] {
                            visited[np] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
        }
        if removed < total_px * 9 / 10 {
            for (p, is_bg) in mask_bg.into_iter().enumerate() {
                if is_bg {
                    buf[p * 4 + 3] = 0;
                }
            }
        } else {
            // Low-contrast / uniform gradient fallback: clear only outer border so subject stays intact
            for y in 0..h {
                for x in 0..w {
                    if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                        let idx = ((y * w + x) as usize) * 4;
                        buf[idx + 3] = 0;
                    }
                }
            }
        }
    }

    Ok((w, h, buf))
}

#[tauri::command]
pub async fn image_generate_candidates(
    state: State<'_, AppState>,
    input: ImageGenerateInput,
) -> AppResult<ImageGenerateResult> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let (remote_model_id, endpoint_url, api_key, ref_images_b64) = {
        let conn = lock_db(&state)?;
        let provider_row: Option<(String, String, Option<String>, i64)> = conn
            .query_row(
                "SELECT m.remote_id, p.id, p.base_url, p.enabled
                 FROM models m
                 JOIN providers p ON p.id = m.provider_id
                 WHERE m.id = ?1",
                [&input.model_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let (remote_id, provider_id, base_url, enabled) = provider_row
            .ok_or_else(|| AppError::invalid("未找到所选图片生成模型对应的提供商配置"))?;
        if enabled == 0 {
            return Err(AppError::invalid("当前图片生成模型所属提供商已停用"));
        }
        let base = base_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .ok_or_else(|| AppError::invalid("图片模型提供商未配置有效的接口地址 (baseUrl)"))?;
        let endpoint = if base.ends_with("/images/generations") {
            base.to_owned()
        } else {
            format!("{}/images/generations", base.trim_end_matches('/'))
        };
        crate::provider::image::validate_image_generation_input(&conn, &input, &endpoint)?;
        // Load real authorized reference image payloads for each reference_id
        let mut ref_images = Vec::with_capacity(input.reference_ids.len());
        for ref_id in &input.reference_ids {
            crate::repo::asset::validate_conversation_asset_access(
                &conn,
                &input.conversation_id,
                ref_id,
            )?;
            let (rec, rel) = crate::repo::asset::get_with_path(&conn, ref_id)?;
            if !rec.confirmed {
                return Err(AppError::invalid(format!(
                    "参考图「{}」尚未确认授权，无法发送给图片生成接口",
                    rec.original_name
                )));
            }
            let bytes = crate::attachments::store::read_object_bytes(
                &state.data_dir,
                &rel,
                &rec.sha256,
            )?;
            ref_images.push(base64::engine::general_purpose::STANDARD.encode(&bytes));
        }
        let key = state.creds.get(&provider_id).ok().flatten();
        (remote_id, endpoint, key, ref_images)
    };

    let cancel = tokio_util::sync::CancellationToken::new();
    let inflight_key = format!("image:{}:{}", input.conversation_id, repo::new_id());
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let gen_res = crate::provider::image::generate_candidates_http_with_refs_cancelable(
        &input,
        &remote_model_id,
        &endpoint_url,
        api_key.as_deref(),
        &ref_images_b64,
        cancel.clone(),
    )
    .await;
    if let Ok(mut map) = state.inflight.lock() {
        map.remove(&inflight_key);
    }
    let result = match gen_res {
        Ok(res) => {
            let bytes: u64 = res
                .candidates
                .iter()
                .filter_map(|c| c.png_base64.as_deref())
                .map(|b| b.len() as u64)
                .sum::<u64>()
                .saturating_add(input.prompt.len() as u64);
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint_url,
                "image",
                bytes.max(1),
                "allowed",
                Some(&input.conversation_id),
                Some(&inflight_key),
            );
            res
        }
        Err(err) => {
            let outcome = if cancel.is_cancelled() { "cancelled" } else { "error" };
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &endpoint_url,
                "image",
                0,
                outcome,
                Some(&input.conversation_id),
                Some(&inflight_key),
            );
            return Err(err);
        }
    };

    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    let refs_json = serde_json::to_string(&input.reference_ids)?;
    for cand in &result.candidates {
        conn.execute(
            "INSERT INTO image_candidates
             (id, conversation_id, prompt, reference_ids_json, seed, model_id, status, png_base64, width, height, error, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                cand.id,
                input.conversation_id,
                input.prompt,
                refs_json,
                cand.seed as i64,
                input.model_id,
                cand.status,
                cand.png_base64,
                cand.width.map(|v| v as i64),
                cand.height.map(|v| v as i64),
                cand.error,
                now,
            ],
        )?;
    }
    Ok(result)
}

#[tauri::command]
pub fn image_commit_candidate(
    state: State<'_, AppState>,
    conversation_id: String,
    candidate_id: String,
    title: Option<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let row: Option<(String, String, Option<i64>, String, Option<String>, Option<i64>, Option<i64>)> =
        conn.query_row(
            "SELECT prompt, reference_ids_json, seed, model_id, png_base64, width, height
             FROM image_candidates WHERE id = ?1 AND conversation_id = ?2",
            params![candidate_id, conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?;
    let (prompt, refs_json, seed, model_id, png_base64, width, height) =
        row.ok_or_else(|| AppError::not_found("图片候选不存在"))?;
    let b64 = png_base64.ok_or_else(|| AppError::invalid("失败的图片候选无法入库存版"))?;
    let payload = json!({
        "schemaVersion": 1,
        "prompt": prompt,
        "referenceIds": serde_json::from_str::<Vec<String>>(&refs_json).unwrap_or_default(),
        "seed": seed,
        "modelId": model_id,
        "width": width.unwrap_or(16),
        "height": height.unwrap_or(16),
        "pngBase64": b64,
    });
    let doc = repo::artifact::create_with_summary(
        &conn,
        &state.data_dir,
        &conversation_id,
        ArtifactType::Image,
        title.as_deref().unwrap_or("生成图片"),
        &serde_json::to_string_pretty(&payload)?,
        None,
        "user",
        Some("确认图片候选并存版"),
        None,
        None,
        None,
        None,
    )?;
    Ok(doc)
}

#[tauri::command]
pub fn image_capabilities_get(model_id: Option<String>) -> AppResult<ImageCapabilities> {
    let key = model_id.unwrap_or_default().trim().to_ascii_lowercase();
    // Only recognized image generation/editing model families declare advanced editing capabilities;
    // unknown or explicitly limited models stay safely restricted to local crop/upscale.
    let known_editor = [
        "gpt-image",
        "gemini-2.5-flash-image",
        "gemini-2.0-flash-preview-image-generation",
        "gemini-2.0-flash-exp-image-generation",
        "flux",
        "imagen",
        "stable-diffusion",
        "seedream",
        "qwen-image",
    ]
    .iter()
    .any(|family| key.contains(family));
    let limited = !known_editor
        || key.contains("basic")
        || key.contains("readonly")
        || key.contains("dall-e-2")
        || key.contains("embedding")
        || key.contains("whisper")
        || key.contains("tts");
    Ok(ImageCapabilities {
        inpaint: !limited,
        outpaint: !limited,
        crop: true,
        upscale: true,
        matting: !limited,
    })
}

#[tauri::command]
pub fn image_edit_apply(
    state: State<'_, AppState>,
    input: ImageEditInput,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &input.conversation_id,
        &input.artifact_id,
        Some(&input.version_id),
    )?;
    if doc.r#type != ArtifactType::Image {
        return Err(AppError::invalid("图像编辑仅适用于图片类型作品"));
    }
    let mut spec: serde_json::Value = serde_json::from_str(&doc.content)
        .map_err(|_| AppError::invalid("图片作品元数据无效"))?;
    // Capability gate: reject edits the declared model cannot perform before touching the image.
    let caps = image_capabilities_get(
        spec.get("modelId")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
    )?;
    if input.mask_id.as_deref().is_some_and(|m| !m.trim().is_empty()) && !caps.inpaint {
        return Err(AppError::invalid("当前图片模型不支持蒙版重绘（缺少 inpaint 能力）"));
    }
    if input.padding.is_some() && !caps.outpaint {
        return Err(AppError::invalid("当前图片模型不支持扩图（缺少 outpaint 能力）"));
    }
    if input.crop.is_some() && !caps.crop {
        return Err(AppError::invalid("当前图片模型不支持裁剪"));
    }
    if input.scale.unwrap_or(1) > 1 && !caps.upscale {
        return Err(AppError::invalid("当前图片模型不支持放大"));
    }
    if input.alpha == Some(true) && !caps.matting {
        return Err(AppError::invalid("当前图片模型不支持透明抠图"));
    }
    let b64 = spec["pngBase64"]
        .as_str()
        .ok_or_else(|| AppError::invalid("图片作品缺少 PNG 数据"))?;
    let raw_png = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| AppError::invalid("图片 Base64 解码失败"))?;
    let (w, h, rgba) = decode_rgba_png(&raw_png)?;
    let (nw, nh, next_rgba) = transform_rgba_image(w, h, &rgba, &input)?;
    let out_png = encode_rgba_png(nw, nh, &next_rgba)?;
    let out_b64 = base64::engine::general_purpose::STANDARD.encode(&out_png);
    spec["width"] = json!(nw);
    spec["height"] = json!(nh);
    spec["pngBase64"] = json!(out_b64);
    spec["lastEditParams"] = input.params.clone();

    let updated = repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &input.artifact_id,
        &input.version_id,
        &serde_json::to_string_pretty(&spec)?,
        None,
        "user",
        Some("图像编辑生成新版本"),
        None,
        None,
        None,
        None,
        None,
    )?;
    Ok(updated)
}

#[cfg(test)]
mod e02 {
    use super::*;
    use crate::contract::{CredentialStore, ImageCropRect, ImagePadding};

    #[test]
    fn regression_png_header_validation_baseline_accepts_known_2x2_png() {
        let png: Vec<u8> = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8DwnwEIGBihgAEABfYBAf1R4yQAAAAASUVORK5CYII=",
        )
        .unwrap();
        let info = crate::export::format::validate_png_bytes(&png).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
    }

    #[test]
    fn gap_image_editing_commands_mask_outpaint_crop_upscale_matting() {
        let caps_full = image_capabilities_get(Some("gpt-image-1".into())).unwrap();
        assert!(caps_full.inpaint && caps_full.outpaint && caps_full.crop && caps_full.upscale && caps_full.matting);
        let caps_basic = image_capabilities_get(Some("basic-readonly".into())).unwrap();
        assert!(!caps_basic.inpaint && !caps_basic.outpaint && !caps_basic.matting);
        // Behavioral pixel verification on deterministic 4x4 PNG
        let src_png = crate::provider::image::synthesize_candidate_png(4, 4, 7).unwrap();
        let (w, h, rgba) = decode_rgba_png(&src_png).unwrap();
        assert_eq!((w, h), (4, 4));
        let corner_before = rgba[0..4].to_vec();

        // 1. Mask edit preserves outside pixels (0,0)
        let (w1, h1, buf1) = transform_rgba_image(
            w,
            h,
            &rgba,
            &ImageEditInput {
                conversation_id: "c".into(),
                artifact_id: "a".into(),
                version_id: "v".into(),
                mask_id: Some("mask-center".into()),
                crop: None,
                padding: None,
                scale: None,
                alpha: None,
                params: json!({"strength": 0.5}),
            },
        )
        .unwrap();
        assert_eq!((w1, h1), (4, 4));
        assert_eq!(&buf1[0..4], corner_before.as_slice());

        // 2. Pad (+2,+2) -> 6x6, Crop (4x4), Upscale (2x) -> 8x8, Matting sets border alpha = 0
        let (w2, h2, buf2) = transform_rgba_image(
            w,
            h,
            &rgba,
            &ImageEditInput {
                conversation_id: "c".into(),
                artifact_id: "a".into(),
                version_id: "v".into(),
                mask_id: None,
                crop: Some(ImageCropRect { x: 1, y: 1, width: 4, height: 4 }),
                padding: Some(ImagePadding { top: 1, right: 1, bottom: 1, left: 1 }),
                scale: Some(2),
                alpha: Some(true),
                params: json!({}),
            },
        )
        .unwrap();
        assert_eq!((w2, h2), (8, 8));
        assert_eq!(buf2[3], 0); // border alpha transparent
        assert_eq!(buf2[((4 * 8 + 4) * 4) + 3], 255); // interior opaque

        // 3. Real PNG Sub-filter (filter=1) decoding verification (Q02-10 E02)
        // Build a 2x1 RGBA PNG with filter byte 1 (Sub): pixel0=(10,20,30,255), diff=(5,10,15,0) -> pixel1=(15,30,45,255)
        let raw_scanline = vec![1u8, 10, 20, 30, 255, 5, 10, 15, 0];
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut enc, &raw_scanline).unwrap();
        let compressed = enc.finish().unwrap();
        let mut png_sub = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let push_chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut h = crc32fast::Hasher::new();
            h.update(kind);
            h.update(data);
            out.extend_from_slice(&h.finalize().to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&2u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        push_chunk(&mut png_sub, b"IHDR", &ihdr);
        push_chunk(&mut png_sub, b"IDAT", &compressed);
        push_chunk(&mut png_sub, b"IEND", &[]);
        let (dw, dh, dec) = decode_rgba_png(&png_sub).unwrap();
        assert_eq!((dw, dh), (2, 1));
        assert_eq!(&dec[0..4], &[10, 20, 30, 255]);
        assert_eq!(&dec[4..8], &[15, 30, 45, 255]);
    }

    fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(kind);
        hasher.update(data);
        out.extend_from_slice(&hasher.finalize().to_be_bytes());
    }

    fn build_png(width: u32, height: u32, color_type: u8, raw_scanlines: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, raw_scanlines).unwrap();
        let compressed = encoder.finish().unwrap();
        build_png_with_idat(width, height, color_type, &compressed)
    }

    fn build_png_with_idat(
        width: u32,
        height: u32,
        color_type: u8,
        idat: &[u8],
    ) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, color_type, 0, 0, 0]);
        push_png_chunk(&mut png, b"IHDR", &ihdr);
        push_png_chunk(&mut png, b"IDAT", idat);
        push_png_chunk(&mut png, b"IEND", &[]);
        png
    }

    #[test]
    fn decode_png_covers_rgb_filters_paeth_and_error_branches() {
        // RGB (color type 2) expands to RGBA with opaque alpha.
        let rgb_png = build_png(1, 1, 2, &[0, 10, 20, 30]);
        assert_eq!(decode_rgba_png(&rgb_png).unwrap(), (1, 1, vec![10, 20, 30, 255]));

        // Up (2) and Average (3) scanline filters.
        let up_png = build_png(1, 2, 6, &[0, 1, 2, 3, 255, 2, 1, 1, 1, 0]);
        let (w, h, up) = decode_rgba_png(&up_png).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(&up[0..4], &[1, 2, 3, 255]);
        assert_eq!(&up[4..8], &[2, 3, 4, 255]);
        let avg_png = build_png(1, 2, 6, &[0, 10, 20, 30, 255, 3, 1, 2, 3, 4]);
        let (_, _, avg) = decode_rgba_png(&avg_png).unwrap();
        assert_eq!(&avg[0..4], &[10, 20, 30, 255]);
        assert_eq!(&avg[4..8], &[6, 12, 18, 131]);

        // Paeth (4) filter exercises all three predictor branches (a, b, c).
        let paeth_png = build_png(
            2,
            2,
            6,
            &[
                0, 5, 0, 0, 0, 0, 0, 0, 0, // row 0: [5,0,0,0] [0,0,0,0]
                4, 5, 0, 0, 0, 0, 0, 0, 0, // row 1: predictor a, b, then c
            ],
        );
        let (_, _, paeth) = decode_rgba_png(&paeth_png).unwrap();
        assert_eq!(&paeth[0..4], &[5, 0, 0, 0]);
        assert_eq!(&paeth[4..8], &[0, 0, 0, 0]);
        assert_eq!(&paeth[8..12], &[10, 0, 0, 0]);
        assert_eq!(&paeth[12..16], &[5, 0, 0, 0]);

        // Unsupported color type (grayscale).
        let gray = build_png(1, 1, 0, &[0, 7]);
        assert_eq!(decode_rgba_png(&gray).unwrap_err().kind, crate::contract::ErrorKind::Invalid);

        // Corrupt zlib stream.
        let corrupt = build_png_with_idat(1, 1, 6, b"not-zlib");
        assert!(decode_rgba_png(&corrupt).unwrap_err().message.contains("解压失败"));

        // Truncated scanline payload.
        let short = build_png(2, 2, 6, &[0, 1, 2, 3]);
        assert!(decode_rgba_png(&short).unwrap_err().message.contains("扫描行长度异常"));

        // Unsupported filter type.
        let bad_filter = build_png(1, 1, 6, &[9, 1, 2, 3, 4]);
        assert!(decode_rgba_png(&bad_filter).unwrap_err().message.contains("滤波类型"));

        // A truncated trailing chunk terminates parsing safely while preserving decoded IDAT.
        let mut valid = encode_rgba_png(1, 1, &[1, 2, 3, 255]).unwrap();
        let iend_pos = valid.len() - 12;
        let truncated_chunk = [0u8, 0, 1, 0, b'X', b'Y', b'Z', b'W'];
        valid.splice(iend_pos..iend_pos, truncated_chunk);
        let (tw, th, decoded) = decode_rgba_png(&valid).unwrap();
        assert_eq!((tw, th), (1, 1));
        assert_eq!(decoded, vec![1, 2, 3, 255]);
    }

    fn edit_input(params: serde_json::Value) -> ImageEditInput {
        ImageEditInput {
            conversation_id: "c".into(),
            artifact_id: "a".into(),
            version_id: "v".into(),
            mask_id: None,
            crop: None,
            padding: None,
            scale: None,
            alpha: None,
            params,
        }
    }

    #[test]
    fn transform_rgba_image_covers_mask_variants_bounds_crop_scale_and_matting() {
        // Mask rect with explicit fill RGB and partial fill defaults.
        let rgba: Vec<u8> = (0..(4 * 4 * 4)).map(|i| if i % 4 == 3 { 255 } else { 100 }).collect();
        let mut input = edit_input(json!({
            "maskRect": {"x": 1, "y": 1, "width": 2, "height": 2},
            "fillR": 10, "fillG": 20, "fillB": 30
        }));
        input.mask_id = Some("mask-1".into());
        let (w, h, out) = transform_rgba_image(4, 4, &rgba, &input).unwrap();
        assert_eq!((w, h), (4, 4));
        let inside = ((1 * 4 + 1) * 4) as usize;
        assert_eq!(&out[inside..inside + 3], &[10, 20, 30]);
        assert_eq!(&out[0..4], &[100, 100, 100, 255]);

        // fillR only clamps to 255 and falls back to r for missing G/B.
        let mut fill_only_r = edit_input(json!({
            "maskRect": {"x": 0, "y": 0, "width": 1, "height": 1},
            "fillR": 300
        }));
        fill_only_r.mask_id = Some("mask".into());
        let (_, _, out) = transform_rgba_image(2, 2, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16], &fill_only_r).unwrap();
        assert_eq!(&out[0..4], &[255, 255, 255, 4]);

        // fillR + fillG without fillB falls back B to R.
        let mut fill_rg = edit_input(json!({
            "maskRect": {"x": 0, "y": 0, "width": 1, "height": 1},
            "fillR": 10, "fillG": 20
        }));
        fill_rg.mask_id = Some("mask".into());
        let (_, _, out) = transform_rgba_image(2, 2, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16], &fill_rg).unwrap();
        assert_eq!(&out[0..4], &[10, 20, 10, 4]);

        // maskRect with only x uses default y/width/height and default paint (no fill).
        let mut partial_rect = edit_input(json!({"maskRect": {"x": 0}}));
        partial_rect.mask_id = Some("mask".into());
        let (w, h, out) = transform_rgba_image(4, 4, &rgba, &partial_rect).unwrap();
        assert_eq!((w, h), (4, 4));
        let painted = ((1 * 4) * 4) as usize;
        assert_eq!(out[painted], 124);
        assert_eq!(out[painted + 1], 88);

        // Whitespace mask id is ignored.
        let mut blank_mask = edit_input(json!({}));
        blank_mask.mask_id = Some("   ".into());
        let (_, _, unchanged) = transform_rgba_image(2, 2, &rgba[..16], &blank_mask).unwrap();
        assert_eq!(unchanged, rgba[..16]);

        // Padding bounds errors.
        let empty_rgba: Vec<u8> = Vec::new();
        let mut zero_pad = edit_input(json!({}));
        zero_pad.padding = Some(ImagePadding { top: 0, right: 0, bottom: 0, left: 0 });
        assert_eq!(
            transform_rgba_image(0, 0, &empty_rgba, &zero_pad).unwrap_err().kind,
            crate::contract::ErrorKind::Invalid
        );
        let mut wide_pad = edit_input(json!({}));
        wide_pad.padding = Some(ImagePadding { top: 0, right: 0, bottom: 0, left: 5000 });
        assert!(transform_rgba_image(4, 4, &rgba, &wide_pad).is_err());
        let mut tall_pad = edit_input(json!({}));
        tall_pad.padding = Some(ImagePadding { top: 5000, right: 0, bottom: 0, left: 0 });
        assert!(transform_rgba_image(4, 4, &rgba, &tall_pad).is_err());

        // Crop bounds errors and clamping.
        for crop in [
            ImageCropRect { x: 0, y: 0, width: 0, height: 1 },
            ImageCropRect { x: 0, y: 0, width: 1, height: 0 },
            ImageCropRect { x: 4, y: 0, width: 1, height: 1 },
            ImageCropRect { x: 0, y: 4, width: 1, height: 1 },
        ] {
            let mut invalid_crop = edit_input(json!({}));
            invalid_crop.crop = Some(crop);
            assert_eq!(
                transform_rgba_image(4, 4, &rgba, &invalid_crop).unwrap_err().kind,
                crate::contract::ErrorKind::Invalid
            );
        }
        let mut clamp_crop = edit_input(json!({}));
        clamp_crop.crop = Some(ImageCropRect { x: 2, y: 2, width: 99, height: 99 });
        let (cw, ch, cropped) = transform_rgba_image(4, 4, &rgba, &clamp_crop).unwrap();
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(cropped.len(), 2 * 2 * 4);

        // Scale errors, no-op scale 1, and nearest-neighbor upscale.
        for scale in [0u32, 5u32] {
            let mut invalid_scale = edit_input(json!({}));
            invalid_scale.scale = Some(scale);
            assert_eq!(
                transform_rgba_image(2, 2, &rgba[..16], &invalid_scale).unwrap_err().kind,
                crate::contract::ErrorKind::Invalid
            );
        }
        let mut scale_one = edit_input(json!({}));
        scale_one.scale = Some(1);
        assert_eq!(
            transform_rgba_image(2, 2, &rgba[..16], &scale_one).unwrap(),
            (2, 2, rgba[..16].to_vec())
        );
        let mut scale_two = edit_input(json!({}));
        scale_two.scale = Some(2);
        let (sw, sh, scaled) = transform_rgba_image(2, 2, &rgba[..16], &scale_two).unwrap();
        assert_eq!((sw, sh), (4, 4));
        assert_eq!(&scaled[0..4], &rgba[0..4]);

        // Uniform image takes the low-contrast fallback (only border alpha cleared).
        let uniform: Vec<u8> = std::iter::repeat([50u8, 60, 70, 255])
            .take(9)
            .flatten()
            .collect();
        let mut matte_uniform = edit_input(json!({"tolerance": 10}));
        matte_uniform.alpha = Some(true);
        let (mw, mh, matted) = transform_rgba_image(3, 3, &uniform, &matte_uniform).unwrap();
        assert_eq!((mw, mh), (3, 3));
        assert_eq!(matted[3], 0);
        assert_eq!(matted[((1 * 3 + 1) * 4) + 3], 255);

        // High-contrast subject keeps its center opaque while the background is cleared.
        let mut subject = vec![0u8; 10 * 10 * 4];
        for y in 0..10usize {
            for x in 0..10usize {
                let idx = (y * 10 + x) * 4;
                let inside = (3..7).contains(&x) && (3..7).contains(&y);
                if inside {
                    subject[idx..idx + 4].copy_from_slice(&[220, 40, 20, 255]);
                } else {
                    subject[idx..idx + 4].copy_from_slice(&[10, 20, 30, 255]);
                }
            }
        }
        let mut matte_subject = edit_input(json!({"tolerance": 5}));
        matte_subject.alpha = Some(true);
        let (_, _, matted_subject) = transform_rgba_image(10, 10, &subject, &matte_subject).unwrap();
        assert_eq!(matted_subject[3], 0);
        assert_eq!(matted_subject[((5 * 10 + 5) * 4) + 3], 255);
        assert_eq!(&matted_subject[((5 * 10 + 5) * 4)..((5 * 10 + 5) * 4) + 3], &[220, 40, 20]);
    }

    #[test]
    fn image_capabilities_cover_known_families_and_limited_tokens() {
        for model in [
            "gpt-image-1",
            "gemini-2.5-flash-image",
            "gemini-2.0-flash-preview-image-generation",
            "gemini-2.0-flash-exp-image-generation",
            "flux-pro",
            "imagen-3",
            "stable-diffusion-xl",
            "seedream-3",
            "qwen-image",
        ] {
            let caps = image_capabilities_get(Some(model.into())).unwrap();
            assert!(caps.inpaint && caps.outpaint && caps.crop && caps.upscale && caps.matting, "{model}");
        }
        for token in ["basic", "readonly", "dall-e-2", "embedding", "whisper", "tts"] {
            let caps = image_capabilities_get(Some(format!("gpt-image-{token}"))).unwrap();
            assert!(!caps.inpaint && !caps.outpaint && caps.crop && caps.upscale && !caps.matting, "{token}");
        }
        for model in [None, Some(String::new()), Some("mystery-model".into())] {
            let caps = image_capabilities_get(model).unwrap();
            assert!(!caps.inpaint && !caps.outpaint && caps.crop && caps.upscale && !caps.matting);
        }
    }

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    fn temp_state() -> (AppState, std::path::PathBuf, std::sync::Arc<crate::contract::InMemoryCredentialStore>) {
        let dir = std::env::temp_dir().join(format!("mc-image-cmd-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let creds = std::sync::Arc::new(crate::contract::InMemoryCredentialStore::new());
        let state = AppState::new_with_data_dir(
            crate::repo::test_conn(),
            creds.clone(),
            dir.clone(),
        )
        .unwrap();
        (state, dir, creds)
    }

    fn insert_provider_and_model(
        state: &AppState,
        base_url: &str,
        remote_id: &str,
    ) -> (String, String) {
        let conn = state.db.lock().unwrap();
        let provider = crate::repo::provider::create(
            &conn,
            &crate::contract::NewProvider {
                name: "Image Provider".into(),
                protocol: crate::contract::Protocol::OpenAiChat,
                base_url: base_url.into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = crate::repo::model::add(&conn, &provider.id, remote_id, "Image Model").unwrap();
        (provider.id, model.id)
    }

    #[tokio::test]
    async fn image_generate_candidates_command_handles_http_refs_errors_and_audit() {
        use axum::extract::State as AxumState;
        use axum::http::{HeaderMap, StatusCode};
        use axum::routing::post;
        use axum::{Json, Router};

        let (state, dir, creds) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Image generate").unwrap()
        };
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let auth_headers = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let app = Router::new()
            .route(
                "/images/generations",
                post(
                    |AxumState((requests, auth_headers)): AxumState<(
                        std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
                        std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>,
                    )>,
                     headers: HeaderMap,
                     Json(body): Json<serde_json::Value>| async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(ToOwned::to_owned);
                        auth_headers.lock().unwrap().push(auth);
                        requests.lock().unwrap().push(body.clone());
                        let seed = body["seed"].as_u64().unwrap_or(1);
                        let png = crate::provider::image::synthesize_candidate_png(4, 3, seed).unwrap();
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
                        (StatusCode::OK, Json(json!({"data": [{"b64_json": b64}]})))
                    },
                ),
            )
            .with_state((requests.clone(), auth_headers.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");

        let (provider_id, model_id) = insert_provider_and_model(&state, &base, "remote-img");
        creds.set(&provider_id, "secret-key").unwrap();

        // Missing model, disabled provider, and blank base URL.
        let mut input = ImageGenerateInput {
            conversation_id: conv.id.clone(),
            prompt: "studio chair".into(),
            reference_ids: Vec::new(),
            count: 1,
            seed: Some(7),
            model_id: "missing-model".into(),
            consent_granted: false,
        };
        assert_eq!(
            image_generate_candidates(command_state(&state), input.clone())
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        input.model_id = model_id.clone();
        {
            let conn = state.db.lock().unwrap();
            crate::repo::provider::update(
                &conn,
                &provider_id,
                &crate::contract::ProviderPatch {
                    enabled: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert!(image_generate_candidates(command_state(&state), input.clone())
            .await
            .unwrap_err()
            .message
            .contains("已停用"));
        {
            let conn = state.db.lock().unwrap();
            crate::repo::provider::update(
                &conn,
                &provider_id,
                &crate::contract::ProviderPatch {
                    enabled: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
            conn.execute("UPDATE providers SET base_url = '' WHERE id = ?1", [&provider_id])
                .unwrap();
        }
        assert!(image_generate_candidates(command_state(&state), input.clone())
            .await
            .unwrap_err()
            .message
            .contains("baseUrl"));
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE providers SET base_url = ?1 WHERE id = ?2",
                rusqlite::params![&base, &provider_id],
            )
            .unwrap();
        }

        // Validation failures before any HTTP call.
        let mut bad = input.clone();
        bad.prompt = "   ".into();
        assert!(image_generate_candidates(command_state(&state), bad).await.is_err());
        let mut bad = input.clone();
        bad.count = 0;
        assert!(image_generate_candidates(command_state(&state), bad).await.is_err());
        let mut bad = input.clone();
        bad.reference_ids = vec!["ref".into()];
        bad.consent_granted = false;
        assert!(image_generate_candidates(command_state(&state), bad).await.is_err());
        let mut missing_ref = input.clone();
        missing_ref.reference_ids = vec!["missing-asset".into()];
        missing_ref.consent_granted = true;
        assert!(image_generate_candidates(command_state(&state), missing_ref)
            .await
            .is_err());

        // Unconfirmed asset is rejected by conversation access validation.
        let unconfirmed = {
            let conn = state.db.lock().unwrap();
            crate::repo::asset::upsert_by_sha256(
                &conn,
                crate::repo::asset::UpsertAssetInput {
                    sha256: "unconfirmed-ref-hash",
                    original_name: "unconfirmed.png",
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: 3,
                    relative_path: "attachments/objects/xx/yy/unconfirmed.png",
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: false,
                },
            )
            .unwrap()
        };
        let mut unconfirmed_input = input.clone();
        unconfirmed_input.reference_ids = vec![unconfirmed.id];
        unconfirmed_input.consent_granted = true;
        assert!(image_generate_candidates(command_state(&state), unconfirmed_input)
            .await
            .unwrap_err()
            .message
            .contains("尚未确认"));

        // Confirmed reference asset is loaded and sent as base64.
        let stored = crate::attachments::store::store_bytes(
            &dir,
            b"reference-image-bytes",
            crate::attachments::sniff::AssetKind::Png,
        )
        .unwrap();
        let confirmed = {
            let conn = state.db.lock().unwrap();
            crate::repo::asset::upsert_by_sha256(
                &conn,
                crate::repo::asset::UpsertAssetInput {
                    sha256: &stored.sha256,
                    original_name: "ref.png",
                    kind: crate::contract::AssetKind::Image,
                    mime: "image/png",
                    size_bytes: stored.size_bytes,
                    relative_path: &stored.relative_path,
                    parse_status: crate::contract::AssetParseStatus::Parsed,
                    parse_error: None,
                    meta: None,
                    confirmed: true,
                },
            )
            .unwrap()
        };
        let mut success_input = input.clone();
        success_input.count = 2;
        success_input.reference_ids = vec![confirmed.id.clone()];
        success_input.consent_granted = true;
        let result = image_generate_candidates(command_state(&state), success_input.clone())
            .await
            .unwrap();
        assert_eq!(result.candidates.len(), 2);
        assert!(result.candidates.iter().all(|c| c.status == "ready"));
        assert_eq!(result.candidates[0].width, Some(4));
        assert_eq!(result.candidates[0].height, Some(3));
        assert_eq!(
            requests.lock().unwrap()[0]["reference_images"][0],
            json!(base64::engine::general_purpose::STANDARD.encode(b"reference-image-bytes"))
        );
        assert_eq!(
            auth_headers.lock().unwrap()[0].as_deref(),
            Some("Bearer secret-key")
        );
        {
            let conn = state.db.lock().unwrap();
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM image_candidates", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 2);
            let audits = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert!(audits.iter().any(|a| {
                a.category == "image"
                    && a.outcome == "allowed"
                    && a.destination == format!("127.0.0.1:{}", addr.port())
                    && a.bytes > 0
            }));
        }

        // Provider base URL already ending in /images/generations is used verbatim.
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE providers SET base_url = ?1 WHERE id = ?2",
                rusqlite::params![format!("{base}/images/generations"), &provider_id],
            )
            .unwrap();
        }
        let mut direct_input = input.clone();
        direct_input.count = 1;
        direct_input.seed = Some(11);
        let direct = image_generate_candidates(command_state(&state), direct_input)
            .await
            .unwrap();
        assert_eq!(direct.candidates.len(), 1);
        assert_eq!(requests.lock().unwrap().len(), 3);

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct ResetRuntimeOffline;
    impl Drop for ResetRuntimeOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    #[tokio::test]
    async fn image_generate_candidates_records_cancelled_and_offline_error_audits() {
        use axum::extract::State as AxumState;
        use axum::routing::post;
        use axum::{Json, Router};

        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetRuntimeOffline;
        crate::runtime::set_strict_offline_active(false);

        let (state, dir, creds) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Image cancel").unwrap()
        };
        let mode = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mode_for_route = mode.clone();
        let app = Router::new()
            .route(
                "/images/generations",
                post(
                    |AxumState(mode): AxumState<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
                     Json(body): Json<serde_json::Value>| async move {
                        let call = mode.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if call == 0 {
                            // Trigger strict offline so the next candidate loop errors without cancel.
                            crate::runtime::set_strict_offline_active(true);
                            let seed = body["seed"].as_u64().unwrap_or(1);
                            let png =
                                crate::provider::image::synthesize_candidate_png(2, 2, seed).unwrap();
                            let b64 =
                                base64::engine::general_purpose::STANDARD.encode(&png);
                            (axum::http::StatusCode::OK, Json(json!({"data": [{"b64_json": b64}]})))
                        } else {
                            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                            (axum::http::StatusCode::OK, Json(json!({"data": []})))
                        }
                    },
                ),
            )
            .with_state(mode_for_route);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let (provider_id, model_id) = insert_provider_and_model(&state, &base, "remote-img");
        creds.set(&provider_id, "key").unwrap();

        let input = ImageGenerateInput {
            conversation_id: conv.id.clone(),
            prompt: "offline switch".into(),
            reference_ids: Vec::new(),
            count: 2,
            seed: Some(1),
            model_id: model_id.clone(),
            consent_granted: true,
        };
        let err = image_generate_candidates(command_state(&state), input)
            .await
            .unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Network);
        {
            let conn = state.db.lock().unwrap();
            let audits = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert!(audits.iter().any(|a| a.category == "image" && a.outcome == "error"));
        }
        crate::runtime::set_strict_offline_active(false);

        // Slow request is cancelled via the inflight map; audit outcome is cancelled.
        let cancel_input = ImageGenerateInput {
            conversation_id: conv.id.clone(),
            prompt: "cancel me".into(),
            reference_ids: Vec::new(),
            count: 1,
            seed: Some(2),
            model_id,
            consent_granted: true,
        };
        let fut = image_generate_candidates(command_state(&state), cancel_input);
        tokio::pin!(fut);
        let cancel_waiter = async {
            loop {
                let token = state
                    .inflight
                    .lock()
                    .unwrap()
                    .values()
                    .next()
                    .cloned();
                if let Some(token) = token {
                    token.cancel();
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        let result = tokio::select! {
            res = &mut fut => res,
            _ = cancel_waiter => fut.as_mut().await,
        };
        let err = result.unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Network);
        {
            let conn = state.db.lock().unwrap();
            let audits = crate::repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert!(audits.iter().any(|a| a.category == "image" && a.outcome == "cancelled"));
        }
        assert!(state.inflight.lock().unwrap().is_empty());

        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_commit_candidate_command_covers_success_defaults_and_errors() {
        let (state, dir, _creds) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Commit candidates").unwrap()
        };
        let other = {
            let conn = state.db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Other").unwrap()
        };
        let png = crate::provider::image::synthesize_candidate_png(2, 2, 9).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        {
            let conn = state.db.lock().unwrap();
            let now = crate::repo::now_ms();
            conn.execute(
                "INSERT INTO image_candidates
                 (id, conversation_id, prompt, reference_ids_json, seed, model_id, status, png_base64, width, height, error, created_at)
                 VALUES ('cand-ok', ?1, 'a cat', '[\"ref-1\"]', 9, 'model-x', 'ready', ?2, 2, 2, NULL, ?3)",
                rusqlite::params![&conv.id, &b64, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO image_candidates
                 (id, conversation_id, prompt, reference_ids_json, seed, model_id, status, png_base64, width, height, error, created_at)
                 VALUES ('cand-defaults', ?1, 'a dog', 'not-json', NULL, 'model-x', 'ready', ?2, NULL, NULL, NULL, ?3)",
                rusqlite::params![&conv.id, &b64, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO image_candidates
                 (id, conversation_id, prompt, reference_ids_json, seed, model_id, status, png_base64, width, height, error, created_at)
                 VALUES ('cand-failed', ?1, 'a bird', '[]', 1, 'model-x', 'failed', NULL, NULL, NULL, 'boom', ?2)",
                rusqlite::params![&conv.id, now],
            )
            .unwrap();
        }
        assert_eq!(
            image_commit_candidate(
                command_state(&state),
                conv.id.clone(),
                "missing".into(),
                None,
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(
            image_commit_candidate(
                command_state(&state),
                other.id.clone(),
                "cand-ok".into(),
                None,
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::NotFound
        );
        assert!(image_commit_candidate(
            command_state(&state),
            conv.id.clone(),
            "cand-failed".into(),
            None,
        )
        .unwrap_err()
        .message
        .contains("失败"));

        let doc = image_commit_candidate(
            command_state(&state),
            conv.id.clone(),
            "cand-ok".into(),
            Some("我的图片".into()),
        )
        .unwrap();
        assert_eq!(doc.r#type, ArtifactType::Image);
        assert_eq!(doc.title, "我的图片");
        let payload: serde_json::Value = serde_json::from_str(&doc.content).unwrap();
        assert_eq!(payload["prompt"], "a cat");
        assert_eq!(payload["referenceIds"], json!(["ref-1"]));
        assert_eq!(payload["seed"], 9);
        assert_eq!(payload["modelId"], "model-x");
        assert_eq!(payload["width"], 2);
        assert_eq!(payload["height"], 2);
        assert_eq!(payload["pngBase64"], b64);

        let default_doc = image_commit_candidate(
            command_state(&state),
            conv.id.clone(),
            "cand-defaults".into(),
            None,
        )
        .unwrap();
        assert_eq!(default_doc.title, "生成图片");
        let default_payload: serde_json::Value = serde_json::from_str(&default_doc.content).unwrap();
        assert_eq!(default_payload["referenceIds"], json!([]));
        assert_eq!(default_payload["width"], 16);
        assert_eq!(default_payload["height"], 16);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_edit_apply_command_covers_capability_gates_decode_errors_and_success() {
        let (state, dir, _creds) = temp_state();
        let conv = {
            let conn = state.db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Edit image").unwrap()
        };
        let png = crate::provider::image::synthesize_candidate_png(4, 4, 7).unwrap();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let create_doc = |kind: ArtifactType, content: &str, title: &str| {
            let conn = state.db.lock().unwrap();
            crate::repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                kind,
                title,
                content,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let markdown = create_doc(ArtifactType::Markdown, "# hi", "Markdown");
        let limited = create_doc(
            ArtifactType::Image,
            &json!({"modelId": "basic-model", "pngBase64": png_b64}).to_string(),
            "Limited",
        );
        let missing_png = create_doc(
            ArtifactType::Image,
            &json!({"modelId": "gpt-image-1"}).to_string(),
            "Missing PNG",
        );
        let bad_b64 = create_doc(
            ArtifactType::Image,
            &json!({"modelId": "gpt-image-1", "pngBase64": "!!!"}).to_string(),
            "Bad Base64",
        );
        let bad_png = create_doc(
            ArtifactType::Image,
            &json!({"modelId": "gpt-image-1", "pngBase64": base64::engine::general_purpose::STANDARD.encode(b"not-a-png")}).to_string(),
            "Bad PNG",
        );
        let editable = create_doc(
            ArtifactType::Image,
            &json!({"modelId": "gpt-image-1", "pngBase64": png_b64, "width": 4, "height": 4}).to_string(),
            "Editable",
        );
        let input = |artifact: &ArtifactDocument| ImageEditInput {
            conversation_id: conv.id.clone(),
            artifact_id: artifact.id.clone(),
            version_id: artifact.version_id.clone(),
            mask_id: None,
            crop: None,
            padding: None,
            scale: None,
            alpha: None,
            params: json!({}),
        };

        assert_eq!(
            image_edit_apply(command_state(&state), input(&markdown))
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        let missing_artifact = ImageEditInput {
            conversation_id: conv.id.clone(),
            artifact_id: "missing".into(),
            version_id: "v".into(),
            mask_id: None,
            crop: None,
            padding: None,
            scale: None,
            alpha: None,
            params: json!({}),
        };
        assert!(image_edit_apply(command_state(&state), missing_artifact).is_err());

        // Capability gates reject inpaint/outpaint/matting for limited models.
        let mut limited_mask = input(&limited);
        limited_mask.mask_id = Some("mask".into());
        assert!(image_edit_apply(command_state(&state), limited_mask)
            .unwrap_err()
            .message
            .contains("蒙版重绘"));
        let mut limited_pad = input(&limited);
        limited_pad.padding = Some(ImagePadding { top: 1, right: 1, bottom: 1, left: 1 });
        assert!(image_edit_apply(command_state(&state), limited_pad)
            .unwrap_err()
            .message
            .contains("扩图"));
        let mut limited_alpha = input(&limited);
        limited_alpha.alpha = Some(true);
        assert!(image_edit_apply(command_state(&state), limited_alpha)
            .unwrap_err()
            .message
            .contains("透明抠图"));

        assert!(image_edit_apply(command_state(&state), input(&missing_png))
            .unwrap_err()
            .message
            .contains("缺少 PNG"));
        assert!(image_edit_apply(command_state(&state), input(&bad_b64))
            .unwrap_err()
            .message
            .contains("Base64"));
        assert!(image_edit_apply(command_state(&state), input(&bad_png)).is_err());

        // Invalid artifact metadata JSON is rejected before touching capabilities.
        let broken_meta = create_doc(ArtifactType::Image, "not-json", "Broken meta");
        assert!(image_edit_apply(command_state(&state), input(&broken_meta))
            .unwrap_err()
            .message
            .contains("元数据无效"));

        // Full edit pipeline: crop, upscale, mask and matting all persist into a new version.
        let mut edit = input(&editable);
        edit.crop = Some(ImageCropRect { x: 0, y: 0, width: 2, height: 2 });
        edit.scale = Some(2);
        edit.mask_id = Some("mask".into());
        edit.params = json!({"maskRect": {"x": 0, "y": 0, "width": 1, "height": 1}, "fillR": 1, "fillG": 2, "fillB": 3});
        let updated = image_edit_apply(command_state(&state), edit.clone()).unwrap();
        assert_eq!(updated.version_number, 2);
        assert_ne!(updated.version_id, editable.version_id);
        let spec: serde_json::Value = serde_json::from_str(&updated.content).unwrap();
        assert_eq!(spec["width"], 4);
        assert_eq!(spec["height"], 4);
        assert_eq!(spec["lastEditParams"], edit.params);
        let out_png = base64::engine::general_purpose::STANDARD
            .decode(spec["pngBase64"].as_str().unwrap())
            .unwrap();
        let (w, h, rgba) = decode_rgba_png(&out_png).unwrap();
        assert_eq!((w, h), (4, 4));
        assert_eq!(&rgba[0..4], &[1, 2, 3, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
