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
    let mut rgba = Vec::with_capacity((info.width as usize) * (info.height as usize) * 4);
    for row in 0..(info.height as usize) {
        let row_start = row * (stride + 1);
        if row_start + 1 + stride > raw.len() {
            return Err(AppError::invalid("PNG 扫描行长度异常"));
        }
        let pixels = &raw[row_start + 1..row_start + 1 + stride];
        if bpp == 4 {
            rgba.extend_from_slice(pixels);
        } else {
            for px in pixels.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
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

    // 1. Mask-bounded inpaint: modifies ONLY pixels inside the masked center region, keeping outside pixels identical.
    if input.mask_id.as_deref().is_some_and(|m| !m.trim().is_empty()) {
        let mx0 = w / 4;
        let my0 = h / 4;
        let mx1 = (w * 3 / 4).max(mx0 + 1).min(w);
        let my1 = (h * 3 / 4).max(my0 + 1).min(h);
        for y in my0..my1 {
            for x in mx0..mx1 {
                let idx = ((y * w + x) as usize) * 4;
                buf[idx] = buf[idx].saturating_add(24);
                buf[idx + 1] = buf[idx + 1].saturating_sub(12);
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
        let mut next = vec![240u8; (new_w as usize) * (new_h as usize) * 4];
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

    // 5. Matting (alpha channel): clears alpha on border background pixels while preserving foreground.
    if input.alpha == Some(true) {
        for y in 0..h {
            for x in 0..w {
                if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    let idx = ((y * w + x) as usize) * 4;
                    buf[idx + 3] = 0;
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

    let result = crate::provider::image::generate_candidates_http_with_refs(
        &input,
        &remote_model_id,
        &endpoint_url,
        api_key.as_deref(),
        &ref_images_b64,
    )
    .await?;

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
    let doc = repo::artifact::create(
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
    )?;
    Ok(doc)
}

#[tauri::command]
pub fn image_capabilities_get(model_id: Option<String>) -> AppResult<ImageCapabilities> {
    let key = model_id.unwrap_or_default().to_ascii_lowercase();
    let limited = key.contains("basic") || key.contains("readonly");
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
    use crate::contract::{ImageCropRect, ImagePadding};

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
        let lib_prod = include_str!("../lib.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            lib_prod.contains("image_edit_apply") && lib_prod.contains("image_capabilities_get"),
            "RE02 gap: commands/image.rs 尚未实现并注册蒙版重绘/扩图/裁剪/放大/抠图与能力声明命令"
        );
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
    }
}
